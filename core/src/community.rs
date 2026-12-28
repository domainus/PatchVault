//! Public GitHub discovery is cached by source. Titles are matched locally.
use crate::{
    catalog::discover_github_user_patches,
    config::{write_atomic, Storage},
    models::{
        CachedCatalog, GithubUserSource, PatchEntry, PatchSourceKind, PatchVaultConfig, SteamGame,
    },
    publishers::HTTP_USER_AGENT,
    store::Portal,
};
use chrono::Utc;
use std::{fs, time::Duration};

fn normalize(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '+')
        .flat_map(char::to_lowercase)
        .collect()
}

fn matches(game: &SteamGame, patch: &PatchEntry) -> bool {
    if let Some(id) = patch.steam_appid.filter(|id| *id != 0) {
        return id == game.appid;
    }
    title_matches(&game.name, &patch.game_title, &patch.description)
}

fn title_matches(title: &str, repo: &str, description: &str) -> bool {
    let project = normalize(repo);
    let game_title = normalize(title);
    let base = [
        "enhancementpatch",
        "englishtranslation",
        "patches",
        "restorationpatch",
        "englishpatch",
        "fantranslation",
        "translationpatch",
        "patch",
    ]
    .into_iter()
    .find_map(|suffix| project.strip_suffix(suffix))
    .unwrap_or(&project);
    if base.chars().count() < 4 {
        return false;
    }
    if game_title == base || game_title == project {
        return true;
    }
    let Some(extra) = game_title.strip_prefix(base) else {
        return false;
    };
    matches!(extra, "en" | "english" | "rpg" | "rpgen" | "rpgenglish")
        && (extra == "en"
            || extra == "english"
            || normalize(description).contains(&format!("{base}rpg")))
}

fn public_releases(
    storage: &Storage,
    user: &GithubUserSource,
    refresh: bool,
) -> crate::error::Result<CachedCatalog> {
    let key = &user.username;
    if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return Err(crate::error::PatchVaultError::InvalidInput(
            "Invalid GitHub owner".into(),
        ));
    }
    let topic = hex::encode(user.topic.as_deref().unwrap_or_default());
    let path = storage
        .data_dir
        .join("cache")
        .join(format!("public-v2-{key}-{topic}.json"));
    let old: Option<CachedCatalog> = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if !refresh
        && old
            .as_ref()
            .and_then(|c| c.refreshed_at)
            .is_some_and(|time| (0..3600).contains(&(Utc::now() - time).num_seconds()))
    {
        return Ok(old.unwrap());
    }
    let client = reqwest::blocking::Client::builder()
        .user_agent(HTTP_USER_AGENT)
        .timeout(Duration::from_secs(5))
        .build()?;
    let mut warnings = vec![];
    let result = discover_github_user_patches(&client, user, None, &mut warnings);
    if result.is_err() || (result.as_ref().is_ok_and(|v| v.is_empty()) && !warnings.is_empty()) {
        if let Some(mut cached) = old {
            cached.warnings.push(format!(
                "GitHub @{} could not fully refresh. Showing saved releases.",
                key
            ));
            return Ok(cached);
        }
    }
    let cached = CachedCatalog {
        refreshed_at: Some(Utc::now()),
        patches: result?,
        warnings,
    };
    write_atomic(&path, &serde_json::to_vec(&cached)?, false)?;
    Ok(cached)
}

pub fn discover(
    storage: &Storage,
    config: &PatchVaultConfig,
    game: &SteamGame,
    refresh: bool,
) -> (Vec<Portal>, Vec<PatchEntry>, Vec<String>) {
    let mut patches = storage.load_catalog_cache().unwrap_or_default().patches;
    let mut warnings = vec![];
    let owner = env!("CARGO_PKG_REPOSITORY")
        .trim_start_matches("https://github.com/")
        .split('/')
        .next()
        .unwrap_or_default();
    let default = GithubUserSource {
        username: owner.into(),
        topic: None,
        enabled: !config
            .github_users
            .iter()
            .any(|u| u.username.eq_ignore_ascii_case(owner)),
    };
    for user in config
        .github_users
        .iter()
        .chain([&default])
        .filter(|u| u.enabled)
    {
        match public_releases(storage, user, refresh) {
            Ok(mut catalog) => {
                patches.append(&mut catalog.patches);
                warnings.append(&mut catalog.warnings);
            }
            Err(_) => warnings.push(format!("GitHub @{} is unavailable.", user.username)),
        }
    }
    let mut links = std::collections::BTreeMap::new();
    let mut direct = std::collections::BTreeMap::new();
    for mut p in patches {
        if p.source_kind != PatchSourceKind::GithubRepo || !matches(game, &p) {
            continue;
        }
        let Some(home) = p
            .homepage
            .as_deref()
            .filter(|s| s.starts_with("https://github.com/"))
        else {
            continue;
        };
        if (p.steam_appid == Some(game.appid) || p.install_rules.python_installer.is_some())
            && !p.tags.iter().any(|t| t == "custom-setup")
        {
            p.steam_appid = Some(game.appid);
            if !game.available_patches.iter().any(|g| g.id == p.id) {
                direct.insert(p.id.clone(), p);
            }
            continue;
        }
        let url = format!("{}/releases/latest", home.trim_end_matches('/'));
        let label = if p.patch_name.starts_with(&format!("{} (", p.game_title)) {
            format!("{} · {}", p.game_title.replace(['-', '_'], " "), p.version)
        } else if p.patch_name.contains(&p.version) {
            p.patch_name
        } else {
            format!("{} · {}", p.patch_name, p.version)
        };
        links.insert(
            url.clone(),
            Portal {
                publisher: format!("GitHub · {label}"),
                instructions: true,
                url,
            },
        );
    }
    (
        links.into_values().collect(),
        direct.into_values().collect(),
        warnings,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_matching_keeps_edition_and_sequel() {
        let repo = "tenka-ran-enhancement-patch";
        let description = "Enhancement patch for Tenka Ran RPG";
        for title in [
            "Tenka Ran RPG",
            "Tenkaran",
            "Tenka Ran EN",
            "Tenka Ran RPG (English)",
        ] {
            assert!(title_matches(title, repo, description));
        }
        for title in ["Tenka Ran 2", "Tenka Ran Demo", "Tenka", "Tenka Ran Deluxe"] {
            assert!(!title_matches(title, repo, description));
        }
        assert!(!title_matches(
            "Another Game RPG",
            "another-game-patch",
            "unrelated"
        ));
        assert!(title_matches("New Game 2", "new-game-2-english-patch", ""));
    }
}

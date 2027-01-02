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

pub fn requires_game_match(patch: &PatchEntry) -> bool {
    patch.install_rules.python_installer.is_some() || patch.tags.iter().any(|t| t == "github-zip")
}

fn matches(game: &SteamGame, patch: &PatchEntry) -> bool {
    if let Some(id) = patch.steam_appid.filter(|id| *id != 0) {
        return id == game.appid;
    }
    if let Some(id) = &game.dlsite_id {
        let text = format!("{} {}", patch.game_title, patch.description);
        let ids = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(str::to_ascii_uppercase)
            .filter(|s| {
                s.strip_prefix("RJ")
                    .is_some_and(|n| n.len() >= 6 && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            return ids.contains(id);
        }
        if patch.game_title == "mgq-save-anywhere-patch" {
            return id == "RJ115697";
        }
    }
    title_matches(&game.name, &patch.game_title, &patch.description)
}

fn title_matches(title: &str, repo: &str, description: &str) -> bool {
    let project = normalize(repo);
    let game_title = normalize(title);
    // The Final Chapter executable also hosts the converted trilogy.
    if project == "mgqsaveanywherepatch"
        && matches!(
            game_title.as_str(),
            "monmusuquestfinalchapterlossmeansvampdevour"
                | "monmusuquestfinalchapter"
                | "monstergirlquestfinalchapter"
                | "monstergirlquestpart3"
                | "mgq3"
                | "もんむすくえすと終章"
        )
    {
        return true;
    }
    // A publisher may use an acronym in the repo and the full edition in its description.
    let lower = description.to_lowercase();
    if let Some((_, target)) = lower.rsplit_once(" for ") {
        let title = target.split(" (").next().unwrap_or_default();
        let full = normalize(title);
        let short = repo.split('-').next().unwrap_or_default().to_lowercase();
        let initials: String = title
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .collect();
        if short.len() >= 3
            && initials.starts_with(&short)
            && (game_title == full || game_title == short)
        {
            return true;
        }
        if full.len() >= 4 && project.starts_with(&full) && game_title == full {
            return true;
        }
        if game_title.starts_with("rj")
            && game_title.len() >= 8
            && game_title[2..].bytes().all(|b| b.is_ascii_digit())
            && target.contains(&format!("({game_title})"))
        {
            return true;
        }
    }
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
        .join(format!("public-v3-{key}-{topic}.json"));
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
    let token = storage
        .find_account(&crate::models::AccountProvider::Github)?
        .and_then(|a| a.bearer_token);
    let github = crate::github::Github {
        client: &client,
        storage,
        token: token.as_deref(),
    };
    let result = discover_github_user_patches(&github, user, &mut warnings);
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
    // The per-owner refresh supersedes older subscribed catalog entries.
    let patches: std::collections::BTreeMap<_, _> =
        patches.into_iter().map(|p| (p.id.clone(), p)).collect();
    let mut links = std::collections::BTreeMap::new();
    let mut direct = std::collections::BTreeMap::new();
    for mut p in patches.into_values() {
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
        if (p.steam_appid == Some(game.appid) || requires_game_match(&p))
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
    fn dlsite_id_survives_renames_and_rejects_other_editions() {
        let mut game: SteamGame = serde_json::from_value(serde_json::json!({
            "appid":3986465771u32, "name":"Renamed", "dlsite_id":"RJ115697",
            "install_dir":"game","install_path":"game","library_path":"lib","size_on_disk":0
        }))
        .unwrap();
        let mut patch: PatchEntry = serde_json::from_value(serde_json::json!({
            "id":"sample", "game_title":"other-patch", "patch_name":"Sample",
            "source_kind":"github_repo", "description":"Patch for another title (rj115697)",
            "download":{"kind":"github_release","owner":"test","repo":"sample"}
        }))
        .unwrap();
        assert!(matches(&game, &patch));
        patch.game_title = "mgq-save-anywhere-patch".into();
        patch.description.clear();
        assert!(matches(&game, &patch));
        game.name = "MGQ3".into();
        game.dlsite_id = Some("RJ1156970".into());
        assert!(!matches(&game, &patch));
    }

    #[test]
    fn abbreviated_repo_preserves_edition() {
        let repo = "mgq-save-anywhere-patch";
        let desc = "Patcher for Monster Girl Quest! Complete Trilogy (English)";
        assert!(title_matches(
            "Monster Girl Quest! Complete Trilogy",
            repo,
            desc
        ));
        assert!(title_matches("MGQ", repo, desc));
        for title in [
            "Monmusu Quest! Final Chapter: Loss Means Vamp Devour",
            "MGQ3",
            "Monster Girl Quest! Part 3",
            "もんむす・くえすと！終章",
        ] {
            assert!(title_matches(title, repo, desc));
        }
        assert!(!title_matches("Monster Girl Quest! Part 2", repo, desc));
        assert!(!title_matches("Monster Girl Quest! Part 1", repo, desc));
        assert!(!title_matches("Monster Girl Quest! Paradox", repo, desc));
    }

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

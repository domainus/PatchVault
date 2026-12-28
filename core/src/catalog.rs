use crate::config::Storage;
use crate::error::{PatchVaultError, Result};
use crate::models::{
    AccountProvider, CachedCatalog, CatalogFeedDocument, FeedSubscription, GithubRepoSource,
    GithubUserSource, PatchDownload, PatchEntry, PatchSourceKind, PatchVaultConfig,
    RepoPatchManifest, SteamGame,
};
use crate::publishers::{build_http_client, fetch_jast_account_patches};
use chrono::Utc;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde_json::Value;

/// Refresh all configured feeds, GitHub users/repos, and signed-in storefront accounts (e.g. JAST USA).
pub fn refresh_all_sources(
    storage: &Storage,
    config: &PatchVaultConfig,
    owned_games: &[SteamGame],
) -> Result<CachedCatalog> {
    let client = build_http_client()?;
    let gh_token = storage
        .find_account(&AccountProvider::Github)?
        .and_then(|a| a.bearer_token);

    let mut patches: Vec<PatchEntry> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // 1. Subscribed JSON catalog feeds.
    for feed in config.feeds.iter().filter(|f| f.enabled) {
        match fetch_catalog_feed(&client, feed, gh_token.as_deref()) {
            Ok(mut items) => patches.append(&mut items),
            Err(e) => warnings.push(format!("Feed '{}' ({}): {e}", feed.name, feed.url)),
        }
    }

    // 2. Auto-discover public GitHub repositories from configured users/orgs.
    for user_src in config.github_users.iter().filter(|u| u.enabled) {
        match discover_github_user_patches(&client, user_src, gh_token.as_deref(), &mut warnings) {
            Ok(mut items) => patches.append(&mut items),
            Err(e) => warnings.push(format!("GitHub user '{}': {e}", user_src.username)),
        }
    }

    // 3. Explicit GitHub repositories (`owner/repo`).
    for repo_src in config.github_repos.iter().filter(|r| r.enabled) {
        match fetch_github_repo_patch(&client, repo_src, gh_token.as_deref()) {
            Ok(Some(item)) => patches.push(item),
            Ok(None) => warnings.push(format!(
                "GitHub repo '{}/{}': no unique patch asset. Check the release and asset_pattern.",
                repo_src.owner, repo_src.repo
            )),
            Err(e) => warnings.push(format!(
                "GitHub repo '{}/{}': {e}",
                repo_src.owner, repo_src.repo
            )),
        }
    }

    // 4. Signed-in JAST USA account library.
    match fetch_jast_account_patches(storage, owned_games, &config.jast_appid_map) {
        Ok(mut items) => patches.append(&mut items),
        Err(e) => warnings.push(format!("JAST USA account sync: {e}")),
    }

    // Deduplicate by patch id (later sources overwrite earlier with same id).
    let mut deduped: std::collections::BTreeMap<String, PatchEntry> =
        std::collections::BTreeMap::new();
    for p in patches {
        deduped.insert(p.id.clone(), p);
    }

    let cached = CachedCatalog {
        refreshed_at: Some(Utc::now()),
        patches: deduped.into_values().collect(),
        warnings,
    };
    storage.save_catalog_cache(&cached)?;
    Ok(cached)
}

pub fn fetch_catalog_feed(
    client: &Client,
    feed: &FeedSubscription,
    gh_token: Option<&str>,
) -> Result<Vec<PatchEntry>> {
    // Support local file:// feeds as well as https:// for testing and offline packs.
    let doc: CatalogFeedDocument = if let Some(path) = feed.url.strip_prefix("file://") {
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str(&raw)?
    } else {
        let mut req = client.get(&feed.url).header(ACCEPT, "application/json");
        if url::Url::parse(&feed.url).is_ok_and(|u| {
            u.scheme() == "https"
                && matches!(
                    u.host_str(),
                    Some("github.com" | "api.github.com" | "raw.githubusercontent.com")
                )
        }) {
            if let Some(tok) = gh_token {
                req = req.header(AUTHORIZATION, format!("Bearer {tok}"));
            }
        }
        let resp = req.send()?;
        if !resp.status().is_success() {
            return Err(PatchVaultError::InvalidInput(format!(
                "HTTP {} fetching feed",
                resp.status()
            )));
        }
        resp.json()?
    };

    let mut out = doc.patches;
    for p in &mut out {
        if p.source_label.is_empty() {
            p.source_label = format!("Feed: {}", doc.name);
        }
    }
    Ok(out)
}

fn github_get_json(client: &Client, url: &str, gh_token: Option<&str>) -> Result<Option<Value>> {
    let mut req = client
        .get(url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(tok) = gh_token {
        req = req.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    let resp = req.send()?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(PatchVaultError::InvalidInput(format!(
            "GitHub API HTTP {} for {url}",
            resp.status()
        )));
    }
    Ok(Some(resp.json()?))
}

pub(crate) fn discover_github_user_patches(
    client: &Client,
    user_src: &GithubUserSource,
    gh_token: Option<&str>,
    warnings: &mut Vec<String>,
) -> Result<Vec<PatchEntry>> {
    let mut repos = Vec::new();
    for page in 1..=100 {
        let url = format!(
            "https://api.github.com/users/{}/repos?per_page=100&sort=updated&page={page}",
            user_src.username
        );
        let Some(val) = github_get_json(client, &url, gh_token)? else {
            return Err(PatchVaultError::NotFound("GitHub user not found".into()));
        };
        let items = val.as_array().ok_or_else(|| {
            PatchVaultError::InvalidInput("Invalid GitHub repository list".into())
        })?;
        repos.extend(items.iter().cloned());
        if items.len() < 100 {
            break;
        }
    }
    let topic_filter = user_src
        .topic
        .as_deref()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty());

    let mut entries = Vec::new();
    for repo in repos {
        let Some(name) = repo.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let topics: Vec<String> = repo
            .get("topics")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.as_str().map(|s| s.to_ascii_lowercase()))
                    .collect()
            })
            .unwrap_or_default();

        if let Some(ref want_topic) = topic_filter {
            if !topics.iter().any(|t| t == want_topic) {
                continue;
            }
        } else {
            // Without an explicit topic, only inspect repos tagged patchvault/steam-patch
            // or explicitly named as patch projects. Other repos can be subscribed by URL.
            let likely = topics.iter().any(|t| {
                matches!(
                    t.as_str(),
                    "patchvault"
                        | "steam-patch"
                        | "vn-patch"
                        | "r18-patch"
                        | "english-patch"
                        | "fan-translation"
                        | "restoration-patch"
                )
            }) || ["-patch", "-patches", "-fan-translation", "-english-translation"]
                .iter().any(|suffix| name.to_ascii_lowercase().ends_with(suffix));
            if !likely {
                continue;
            }
        }

        let src = GithubRepoSource {
            owner: user_src.username.clone(),
            repo: name.to_string(),
            steam_appid_override: None,
            enabled: true,
        };
        match fetch_github_repo_patch(client, &src, gh_token) {
            Ok(Some(entry)) => entries.push(entry),
            Ok(None) => warnings.push(format!(
                "GitHub {name}: no unique patch asset. Check the release and asset_pattern."
            )),
            Err(e) => warnings.push(format!("GitHub {name}: {e}")),
        }
    }

    Ok(entries)
}

/// Fetch patch metadata from a GitHub repository (`patchvault.json` + latest release asset).
pub fn fetch_github_repo_patch(
    client: &Client,
    src: &GithubRepoSource,
    gh_token: Option<&str>,
) -> Result<Option<PatchEntry>> {
    // 1. Check repo metadata for default branch & description.
    let repo_url = format!("https://api.github.com/repos/{}/{}", src.owner, src.repo);
    let Some(repo_meta) = github_get_json(client, &repo_url, gh_token)? else {
        return Ok(None);
    };
    let repo_desc = repo_meta
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // 2. Try reading `patchvault.json` from default branch.
    let mut mreq = client.get(format!("{repo_url}/contents/patchvault.json"))
        .header(ACCEPT, "application/vnd.github.raw+json");
    if let Some(tok) = gh_token {
        mreq = mreq.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    let response = mreq.send()?;
    let manifest: Option<RepoPatchManifest> = if response.status() == reqwest::StatusCode::NOT_FOUND
    {
        None
    } else {
        Some(response.error_for_status()?.json()?)
    };

    // 3. Fetch latest release (or first release if prerelease).
    let latest_url = format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        src.owner, src.repo
    );
    let release = match github_get_json(client, &latest_url, gh_token)? {
        Some(r) => Some(r),
        None => {
            let list_url = format!(
                "https://api.github.com/repos/{}/{}/releases?per_page=1",
                src.owner, src.repo
            );
            github_get_json(client, &list_url, gh_token)?
                .and_then(|v| v.as_array().and_then(|a| a.first().cloned()))
        }
    };

    Ok(release_patch(src, repo_desc, manifest, release))
}

fn release_patch(
    src: &GithubRepoSource,
    repo_desc: String,
    manifest: Option<RepoPatchManifest>,
    release: Option<Value>,
) -> Option<PatchEntry> {
    let (tag, asset_name, download_url, size_bytes) = extract_best_release_asset(
        release.as_ref(),
        manifest.as_ref().and_then(|m| m.asset_pattern.as_deref()),
    );

    download_url.as_ref()?;

    let id = manifest
        .as_ref()
        .and_then(|m| m.id.clone())
        .unwrap_or_else(|| {
            format!(
                "gh-{}-{}",
                src.owner.to_lowercase(),
                src.repo.to_lowercase()
            )
        });
    let steam_appid = src
        .steam_appid_override
        .or_else(|| manifest.as_ref().and_then(|m| m.steam_appid));
    let game_title = manifest
        .as_ref()
        .map(|m| m.game_title.clone())
        .unwrap_or_else(|| src.repo.clone());
    let patch_name = manifest
        .as_ref()
        .map(|m| m.patch_name.clone())
        .unwrap_or_else(|| format!("{} ({})", src.repo, tag.as_deref().unwrap_or("latest")));
    let version = manifest
        .as_ref()
        .and_then(|m| m.version.clone())
        .or_else(|| tag.clone())
        .unwrap_or_else(|| "latest".into());
    let publisher = manifest
        .as_ref()
        .and_then(|m| m.publisher.clone())
        .unwrap_or_else(|| src.owner.clone());
    let description = manifest
        .as_ref()
        .map(|m| m.description.clone())
        .filter(|d| !d.is_empty())
        .unwrap_or(repo_desc);
    let mut sha256 = manifest.as_ref().and_then(|m| m.sha256.clone());
    let mut tags = manifest
        .as_ref()
        .map(|m| m.tags.clone())
        .unwrap_or_default();
    let mut install_rules = manifest.as_ref().map(|m| m.install_rules.clone()).unwrap_or_default();
    let notes = release.as_ref().and_then(|r| r["body"].as_str()).unwrap_or_default();
    if install_rules.python_installer.is_none() {
        match crate::python_setup::entrypoint(notes) {
            Ok(script) => install_rules.python_installer = script,
            Err(_) => tags.push("custom-setup".into()),
        }
    }
    if sha256.is_none() {
        sha256 = release.as_ref()
            .and_then(|r| r["assets"].as_array())
            .and_then(|assets| assets.iter().find(|a| a["name"].as_str() == asset_name.as_deref()))
            .and_then(|asset| asset["digest"].as_str()?.strip_prefix("sha256:"))
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned);
    }
    if install_rules.python_installer.is_some() {
        if !crate::python_setup::available() || sha256.is_none() {
            tags.push("custom-setup".into());
        }
    } else if manifest.is_none()
        && asset_name.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".zip"))
    {
        if sha256.is_some() {
            tags.push("github-zip".into());
        } else {
            tags.push("custom-setup".into());
        }
    }
    if !tags.iter().any(|t| t == "github") {
        tags.push("github".into());
    }
    let category = manifest.as_ref().and_then(|m| m.category.clone());

    Some(PatchEntry {
        id,
        steam_appid,
        game_title,
        patch_name,
        version,
        publisher,
        source_kind: PatchSourceKind::GithubRepo,
        source_label: format!("GitHub: {}/{}", src.owner, src.repo),
        category,
        description,
        homepage: Some(format!("https://github.com/{}/{}", src.owner, src.repo)),
        sha256,
        size_bytes,
        tags,
        download: PatchDownload::GithubRelease {
            owner: src.owner.clone(),
            repo: src.repo.clone(),
            tag,
            asset_name,
            download_url,
        },
        install_rules,
    })
}

pub fn resolve_github_release_asset(
    owner: &str,
    repo: &str,
    tag: Option<&str>,
    asset_pattern: Option<&str>,
    gh_token: Option<&str>,
) -> Result<(String, String)> {
    let client = build_http_client()?;
    let url = match tag {
        Some(t) if !t.is_empty() && t != "latest" => {
            format!("https://api.github.com/repos/{owner}/{repo}/releases/tags/{t}")
        }
        _ => format!("https://api.github.com/repos/{owner}/{repo}/releases/latest"),
    };
    let Some(release) = github_get_json(&client, &url, gh_token)? else {
        return Err(PatchVaultError::NotFound(format!(
            "No GitHub release found for {owner}/{repo}"
        )));
    };
    let (_, name, dl, _) = extract_best_release_asset(Some(&release), asset_pattern);
    match (name, dl) {
        (Some(n), Some(u)) => Ok((n, u)),
        _ => Err(PatchVaultError::NotFound(format!(
            "No downloadable patch asset found in latest release of {owner}/{repo}"
        ))),
    }
}

fn extract_best_release_asset(
    release: Option<&Value>,
    pattern: Option<&str>,
) -> (Option<String>, Option<String>, Option<String>, Option<u64>) {
    let Some(rel) = release else {
        return (None, None, None, None);
    };
    let tag = rel
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(String::from);
    let assets = rel
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    // Never pick a checksum, or guess between language/platform variants.
    let mut candidates = assets.iter().filter(|a| {
        let Some(name) = a["name"].as_str() else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        (crate::formats::archive(&name)
            || [".dll", ".xp3", ".exe", ".dat", ".pac", ".arc"]
                .iter()
                .any(|ext| name.ends_with(ext)))
            && pattern.is_none_or(|p| name.contains(&p.to_ascii_lowercase()))
    });
    let pick = candidates.next();
    if candidates.next().is_some() {
        return (tag, None, None, None);
    }

    if let Some(asset) = pick {
        let name = asset.get("name").and_then(|v| v.as_str()).map(String::from);
        let dl = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .map(String::from);
        let size = asset.get("size").and_then(|v| v.as_u64());
        (tag, name, dl, size)
    } else {
        (tag, None, None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifestless_zip_matches_installs_updates_and_restores() {
        use crate::{community, installer, steam};
        use std::{fs, io::Write};

        let tmp = tempfile::tempdir().unwrap();
        let storage = Storage::new(Some(tmp.path().join("storage"))).unwrap();
        let root = tmp.path().join("game");
        fs::create_dir_all(root.join("Data")).unwrap();
        let script = root.join("Data/Scripts.rvdata2");
        fs::write(&script, b"original").unwrap();
        let mut game: SteamGame = serde_json::from_value(serde_json::json!({
            "appid": 123, "name": "Example RPG", "install_dir": "game",
            "install_path": root, "library_path": tmp.path(), "size_on_disk": 8
        })).unwrap();
        let src = GithubRepoSource {
            owner: "domainus".into(), repo: "example-enhancement-patch".into(),
            enabled: true, steam_appid_override: None,
        };
        let archive = tmp.path().join("patch.zip");
        for version in ["v1", "v2"] {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("Data/Scripts.rvdata2", opts).unwrap();
            zip.write_all(version.as_bytes()).unwrap();
            zip.start_file("scaler.dll", opts).unwrap();
            zip.write_all(b"fixture").unwrap();
            zip.finish().unwrap();
            let digest = steam::sha256_file(&archive).unwrap();
            let release = serde_json::json!({"tag_name": version, "assets": [{
                "name": "patch.ZIP", "digest": format!("sha256:{digest}"),
                "browser_download_url": "https://github.com/domainus/example-enhancement-patch/releases/download/test/patch.ZIP"
            }]});
            let entry = release_patch(&src, "Patch for Example RPG".into(), None, Some(release)).unwrap();
            assert_eq!(entry.sha256.as_ref(), Some(&digest));
            assert!(entry.steam_appid.is_none());
            let cache = CachedCatalog {
                refreshed_at: Some(Utc::now()), patches: vec![entry], warnings: vec![],
            };
            let path = storage.data_dir.join("cache/public-v3-domainus-.json");
            crate::config::write_atomic(&path, &serde_json::to_vec(&cache).unwrap(), false).unwrap();
            let (links, mut direct, warnings) =
                community::discover(&storage, &PatchVaultConfig::default(), &game, false);
            assert!(links.is_empty() && warnings.is_empty());
            let mut patch = direct.pop().unwrap();
            assert_eq!(patch.steam_appid, Some(game.appid));
            assert!(patch.install_rules.python_installer.is_none());
            // Substitute the local fixture only at the download boundary.
            patch.download = PatchDownload::LocalPath { path: archive.display().to_string() };
            if version == "v1" {
                installer::install_patch(&storage, &game, &patch).unwrap();
            } else {
                let id = &game.installed_patches[0].receipt.patch_id;
                installer::update_installed_patch(&storage, &game, id, &[patch]).unwrap();
            }
            game.installed_patches = steam::inspect_game_receipts(&root, None);
            assert_eq!(game.installed_patches.len(), 1);
            assert_eq!(game.installed_patches[0].receipt.version, version);
            assert_eq!(fs::read(&script).unwrap(), version.as_bytes());
        }
        installer::uninstall_patch(&game, &game.installed_patches[0].receipt.patch_id).unwrap();
        assert_eq!(fs::read(&script).unwrap(), b"original");
        assert!(!root.join("scaler.dll").exists());
    }

    #[test]
    fn release_ambiguity_requires_asset_pattern() {
        let release = serde_json::json!({"assets":[{"name":"en.zip.sha256"},{"name":"en.zip"},{"name":"jp.zip"}]});
        assert!(extract_best_release_asset(Some(&release), None).1.is_none());
        assert_eq!(
            extract_best_release_asset(Some(&release), Some("en.zip"))
                .1
                .as_deref(),
            Some("en.zip")
        );
        assert!(extract_best_release_asset(Some(&release), Some("sha256"))
            .1
            .is_none());
    }
}

use crate::config::Storage;
use crate::error::{PatchVaultError, Result};
use crate::models::{
    AccountProvider, ArchiveOrgPatchFile, ArchiveOrgSearchResult, InstallRules, PatchCategory,
    PatchDownload, PatchEntry, PatchSourceKind, SteamGame, StoredAccount, VndbPatchHint,
    VndbReleaseInfo,
};
use chrono::Utc;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub const HTTP_USER_AGENT: &str = "OpenAI File Downloader, XaiImageApiFetch/1.0";

const JAST_BASE_API: &str = "https://app.jaststore.com/api/v2";

pub fn build_http_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(HTTP_USER_AGENT)
        .timeout(Duration::from_secs(45))
        .build()?)
}

// ============================================================================
// JAST USA Account Auth & Library Integration (live Sylius API v2)
// ============================================================================

#[derive(Debug, Serialize)]
struct JastAuthRequest<'a> {
    email: &'a str,
    password: &'a str,
    remember_me: i32,
}

#[derive(Debug, Deserialize)]
struct JastAuthResponse {
    token: String,
    #[serde(default)]
    customer: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Debug, Serialize)]
struct JastGenerateLinkRequest {
    downloaded: bool,
    #[serde(rename = "gameLinkId")]
    game_link_id: i64,
    #[serde(rename = "gameId")]
    game_id: i64,
    #[serde(rename = "type")]
    link_type: String,
}

#[derive(Debug, Deserialize)]
struct JastGenerateLinkResponse {
    url: String,
}

/// Sign into JAST USA with email + password; returns a StoredAccount containing ONLY tokens
/// (plaintext password is never stored on disk).
pub fn jast_login(email: &str, password: &str) -> Result<StoredAccount> {
    if !email.contains('@') || password.is_empty() {
        return Err(PatchVaultError::InvalidInput(
            "Valid JAST USA email and non-empty password are required".into(),
        ));
    }
    let client = build_http_client()?;
    let url = format!("{JAST_BASE_API}/shop/customers/token");
    let resp = client
        .post(&url)
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .json(&JastAuthRequest {
            email,
            password,
            remember_me: 1,
        })
        .send()?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(PatchVaultError::Auth {
            provider: "jast_usa".into(),
            message: "Invalid JAST USA email or password".into(),
        });
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        return Err(PatchVaultError::Auth {
            provider: "jast_usa".into(),
            message: format!("JAST USA login failed (HTTP {status}): {body}"),
        });
    }

    let parsed: JastAuthResponse = resp.json()?;
    Ok(StoredAccount {
        provider: AccountProvider::JastUsa,
        label: email.to_string(),
        email: Some(email.to_string()),
        customer_id: parsed.customer,
        bearer_token: Some(parsed.token),
        refresh_token: parsed.refresh_token,
        cookie_header: None,
        domains: AccountProvider::JastUsa.default_domains(),
        updated_at: Utc::now(),
    })
}

/// Refresh a JAST USA JWT using the stored refresh token.
pub fn jast_refresh_token(storage: &Storage, account: &StoredAccount) -> Result<StoredAccount> {
    let refresh = account
        .refresh_token
        .as_deref()
        .ok_or_else(|| PatchVaultError::Auth {
            provider: "jast_usa".into(),
            message: "No refresh token stored; please sign into JAST USA again".into(),
        })?;
    let client = build_http_client()?;
    let url = format!("{JAST_BASE_API}/shop/authentication-refresh?refresh_token={refresh}");
    let resp = client.get(&url).header(ACCEPT, "application/json").send()?;
    if !resp.status().is_success() {
        return Err(PatchVaultError::Auth {
            provider: "jast_usa".into(),
            message: format!("JAST USA token refresh failed (HTTP {})", resp.status()),
        });
    }
    let parsed: JastAuthResponse = resp.json()?;
    let mut updated = account.clone();
    updated.bearer_token = Some(parsed.token);
    if parsed.refresh_token.is_some() {
        updated.refresh_token = parsed.refresh_token;
    }
    updated.updated_at = Utc::now();
    storage.upsert_account(updated.clone())?;
    Ok(updated)
}

/// Execute an authenticated GET against JAST USA, refreshing once on 401.
fn jast_authed_get(storage: &Storage, account: &mut StoredAccount, url: &str) -> Result<Value> {
    let client = build_http_client()?;
    for attempt in 0..2 {
        let token = account
            .bearer_token
            .as_deref()
            .ok_or_else(|| PatchVaultError::Auth {
                provider: "jast_usa".into(),
                message: "Not signed into JAST USA".into(),
            })?;
        let resp = client
            .get(url)
            .header(ACCEPT, "application/json")
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            *account = jast_refresh_token(storage, account)?;
            continue;
        }
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Value::Null);
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            return Err(PatchVaultError::Auth {
                provider: "jast_usa".into(),
                message: format!("JAST API error (HTTP {status}): {body}"),
            });
        }
        return Ok(resp.json()?);
    }
    Err(PatchVaultError::Auth {
        provider: "jast_usa".into(),
        message: "JAST USA session expired; please sign in again".into(),
    })
}

/// Generate a fresh signed direct download URL for a JAST USA account patch link.
pub fn jast_generate_download_url(
    storage: &Storage,
    game_id: i64,
    game_link_id: i64,
) -> Result<String> {
    let mut account = storage
        .find_account(&AccountProvider::JastUsa)?
        .ok_or_else(|| PatchVaultError::Auth {
            provider: "jast_usa".into(),
            message: "Sign into your JAST USA account in Settings -> Accounts first".into(),
        })?;
    let client = build_http_client()?;
    let url = format!("{JAST_BASE_API}/shop/account/user-games/generate-link");
    let body = JastGenerateLinkRequest {
        downloaded: true,
        game_link_id,
        game_id,
        link_type: "default".into(),
    };
    for attempt in 0..2 {
        let token = account
            .bearer_token
            .as_deref()
            .ok_or_else(|| PatchVaultError::Auth {
                provider: "jast_usa".into(),
                message: "Missing JAST USA token".into(),
            })?;
        let resp = client
            .post(&url)
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .json(&body)
            .send()?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            account = jast_refresh_token(storage, &account)?;
            continue;
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().unwrap_or_default();
            return Err(PatchVaultError::Auth {
                provider: "jast_usa".into(),
                message: format!("Failed to generate JAST download link (HTTP {status}): {text}"),
            });
        }
        let parsed: JastGenerateLinkResponse = resp.json()?;
        return Ok(parsed.url);
    }
    Err(PatchVaultError::Auth {
        provider: "jast_usa".into(),
        message: "JAST USA authentication expired".into(),
    })
}

/// Fetch all patches/downloads available on the user's signed-in JAST USA account,
/// matching them to owned Steam games via explicit mapping or normalized title match.
pub fn fetch_jast_account_patches(
    storage: &Storage,
    owned_games: &[SteamGame],
    explicit_map: &std::collections::BTreeMap<String, u32>,
) -> Result<Vec<PatchEntry>> {
    let Some(mut account) = storage.find_account(&AccountProvider::JastUsa)? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    let mut page = 1usize;

    loop {
        let url = format!(
            "{JAST_BASE_API}/shop/account/user-games?localeCode=en_US&phrase=&page={page}&itemsPerPage=1000"
        );
        let resp = jast_authed_get(storage, &mut account, &url)?;
        if resp.is_null() {
            break;
        }
        let products = resp
            .get("products")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if products.is_empty() {
            break;
        }

        for product in &products {
            let product_name = product
                .pointer("/variant/productName")
                .and_then(|v| v.as_str())
                .unwrap_or("JAST Product")
                .to_string();

            let translation_id = product
                .pointer("/game/translations/en_US/id")
                .and_then(|v| v.as_i64())
                .or_else(|| {
                    product
                        .pointer("/game/translations/en_US/@id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.rsplit('/').next())
                        .and_then(|n| n.parse::<i64>().ok())
                });

            let Some(tid) = translation_id else {
                continue;
            };

            let tr_url = format!("{JAST_BASE_API}/shop/account/game-translations/{tid}");
            let Ok(tr) = jast_authed_get(storage, &mut account, &tr_url) else {
                continue;
            };

            // Prioritize explicit patch links, then extra/path links whose label mentions patch/18+/dlc/steam.
            let mut candidate_links: Vec<(&str, &Value)> = Vec::new();
            if let Some(arr) = tr.get("gamePatchLinks").and_then(|v| v.as_array()) {
                for l in arr {
                    candidate_links.push(("patch", l));
                }
            }
            if let Some(arr) = tr.get("gameExtraLinks").and_then(|v| v.as_array()) {
                for l in arr {
                    candidate_links.push(("extra", l));
                }
            }
            if let Some(arr) = tr.get("gamePathLinks").and_then(|v| v.as_array()) {
                let is_patch_product = product_name.to_ascii_lowercase().contains("patch")
                    || product_name.to_ascii_lowercase().contains("dlc")
                    || product_name.to_ascii_lowercase().contains("18+");
                if is_patch_product {
                    for l in arr {
                        candidate_links.push(("product", l));
                    }
                }
            }

            for (bucket, link) in candidate_links {
                let Some(game_id) = link.get("gameId").and_then(|v| v.as_i64()) else {
                    continue;
                };
                let Some(game_link_id) = link.get("gameLinkId").and_then(|v| v.as_i64()) else {
                    continue;
                };
                let label = link
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("JAST Download")
                    .to_string();
                if bucket=="extra" && !["patch","18+","dlc","restoration","uncensor","translation"].iter().any(|word|label.to_lowercase().contains(word)) {
                    continue;
                }
                let version = link
                    .get("version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("account")
                    .to_string();

                let matched_appid = explicit_map
                    .get(&game_id.to_string())
                    .copied()
                    .or_else(|| match_steam_appid_by_title(&product_name, owned_games));

                entries.push(PatchEntry {
                    id: format!("jast-{game_id}-{game_link_id}"),
                    steam_appid: matched_appid,
                    game_title: clean_patch_title(&product_name),
                    patch_name: format!("{product_name} — {label}"),
                    version,
                    publisher: "JAST USA".into(),
                    source_kind: PatchSourceKind::JastUsa,
                    source_label: format!("JAST Account ({})", account.label),
                    category: Some(PatchCategory::Adult18),
                    description: format!("Owned JAST USA {bucket} download ({label})."),
                    homepage: Some("https://jastusa.com/my-account".into()),
                    sha256: None,
                    size_bytes: None,
                    tags: vec!["jast".into(), "account".into(), "18+".into(), bucket.into()],
                    download: PatchDownload::JastLink {
                        game_id,
                        game_link_id,
                        product_name: Some(product_name.clone()),
                        label: Some(label),
                    },
                    install_rules: InstallRules::default(),
                });
            }
        }

        let pages = resp.get("pages").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        if page >= pages {
            break;
        }
        page += 1;
    }

    Ok(entries)
}

// ============================================================================
// Targeted Publisher URL Resolver (Kagura, Shiravune, JAST, NekoNyan, GitHub)
// ============================================================================

/// Inspect any user-supplied URL (publisher download page/link, GitHub repo, or direct archive)
/// and construct a normalized PatchEntry with publisher-specific install hints.
pub fn resolve_patch_url(
    raw_url: &str,
    steam_appid: Option<u32>,
    game_title_hint: Option<&str>,
) -> Result<PatchEntry> {
    let parsed = url::Url::parse(raw_url)?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let filename = parsed
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // GitHub repository URL -> delegate to GithubRelease download kind.
    if host == "github.com" {
        let segs: Vec<&str> = parsed
            .path_segments()
            .map(|c| c.filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if segs.len() >= 2 && !raw_url.contains("/releases/download/") {
            let owner = segs[0].to_string();
            let repo = segs[1].trim_end_matches(".git").to_string();
            let title = game_title_hint.unwrap_or(&repo).to_string();
            return Ok(PatchEntry {
                id: format!("gh-{}-{}", owner.to_lowercase(), repo.to_lowercase()),
                steam_appid,
                game_title: title,
                patch_name: format!("{owner}/{repo} (Latest Release)"),
                version: "latest".into(),
                publisher: owner.clone(),
                source_kind: PatchSourceKind::GithubRepo,
                source_label: format!("GitHub: {owner}/{repo}"),
                category: None,
                description: format!("Public GitHub patch repository {owner}/{repo}"),
                homepage: Some(format!("https://github.com/{owner}/{repo}")),
                sha256: None,
                size_bytes: None,
                tags: vec!["github".into(), "custom".into()],
                download: PatchDownload::GithubRelease {
                    owner,
                    repo,
                    tag: None,
                    asset_name: None,
                    download_url: None,
                },
                install_rules: InstallRules::default(),
            });
        }
    }

    let domain = |name: &str| host == name || host.ends_with(&format!(".{name}"));
    let (publisher, source_kind, requires_account, mut rules) = if domain("kagurafan.com")
        || domain("kaguragames.com") || host == "kaguraserver.com"
    {
        (
            "Kagura Games",
            PatchSourceKind::KaguraGames,
            None,
            InstallRules::default(),
        )
    } else if domain("shiravune.com")
        || domain("johren.games")
        || domain("patch.moe")
    {
        let acct = if domain("johren.games") {
            Some(AccountProvider::Johren)
        } else {
            None
        };
        (
            "Shiravune / Johren",
            PatchSourceKind::Shiravune,
            acct,
            InstallRules::default(),
        )
    } else if domain("jastusa.com") || domain("jaststore.com") {
        (
            "JAST USA",
            PatchSourceKind::JastUsa,
            Some(AccountProvider::JastUsa),
            InstallRules::default(),
        )
    } else if domain("nekonyansoft.com") {
        (
            "NekoNyan",
            PatchSourceKind::Nekonyan,
            None,
            InstallRules::default(),
        )
    } else if domain("denpasoft.com") {
        (
            "Denpasoft",
            PatchSourceKind::Denpasoft,
            Some(AccountProvider::Denpasoft),
            InstallRules::default(),
        )
    } else if domain("mangagamer.com") {
        (
            "MangaGamer",
            PatchSourceKind::MangaGamer,
            Some(AccountProvider::MangaGamer),
            InstallRules::default(),
        )
    } else if domain("archive.org") {
        (
            "Internet Archive",
            PatchSourceKind::ArchiveOrg,
            None,
            InstallRules::default(),
        )
    } else {
        (
            "Direct URL",
            PatchSourceKind::DirectUrl,
            None,
            InstallRules::default(),
        )
    };

    // Detect category and Proton launch/locale hints from filename.
    let mut inferred_category: Option<PatchCategory> = None;
    if let Some(ref fname) = filename {
        let lower = fname.to_ascii_lowercase();
        if lower.ends_with(".dll") {
            let stem = lower.trim_end_matches(".dll");
            rules.dll_overrides.push(format!("{stem}=n,b"));
            rules.launch_options_hint =
                Some(format!(r#"WINEDLLOVERRIDES="{stem}=n,b" %command%"#));
        }
        let (cat, _order, is_exe, locale) = classify_archive_file(&lower, "");
        if domain("archive.org") || lower.contains("append") || lower.contains("_ap") || lower.contains("english") {
            inferred_category = Some(cat);
        }
        if is_exe && rules.launch_options_hint.is_none() {
            if let Some(loc) = locale {
                rules.launch_options_hint = Some(format!("{loc} %command%"));
            }
        }
    }

    let filename=if host=="kaguraserver.com" {
        filename.map(|name|name.replace("%20"," "))
    } else {filename};
    let clean_name = filename
        .clone()
        .unwrap_or_else(|| format!("{publisher} Patch"));
    let game_title = game_title_hint.unwrap_or(&clean_name).to_string();
    let id = format!(
        "url-{:x}",
        simple_hash(&format!("{raw_url}-{}", steam_appid.unwrap_or(0)))
    );

    Ok(PatchEntry {
        id,
        steam_appid,
        game_title,
        patch_name: clean_name,
        version: "direct".into(),
        publisher: publisher.into(),
        source_kind,
        source_label: format!("{publisher} ({host})"),
        category: inferred_category,
        description: format!("Resolved from {raw_url}"),
        homepage: Some(raw_url.to_string()),
        sha256: None,
        size_bytes: None,
        tags: vec!["18+".into(), publisher.to_ascii_lowercase()],
        download: PatchDownload::DirectUrl {
            url: raw_url.to_string(),
            filename,
            requires_account,
        },
        install_rules: rules,
    })
}

// ============================================================================
// VNDB API v2 Steam AppID & Title Lookup (https://api.vndb.org/kana/release)
// ============================================================================

#[allow(dead_code)]
pub fn lookup_vndb_for_steam_appid(steam_appid: u32) -> Result<Option<VndbPatchHint>> {
    lookup_vndb_for_game(Some(steam_appid), None)
}

fn is_translation_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    ["translation", "english patch", "english fan patch", "fan tl", "fan-tl"]
        .iter()
        .any(|term| lower.contains(term))
}

pub fn lookup_vndb_for_game(
    steam_appid: Option<u32>,
    title_hint: Option<&str>,
) -> Result<Option<VndbPatchHint>> {
    let client = Client::builder().user_agent(HTTP_USER_AGENT).timeout(Duration::from_secs(5)).build()?;
    let mut vn_id = String::new();
    let mut vn_title = String::new();
    let mut steam_release_censored = true;

    if let Some(appid) = steam_appid.filter(|&id| id > 0) {
        let payload = serde_json::json!({
            "filters": ["extlink", "=", ["steam", appid.to_string()]],
            "fields": "id, title, minage, has_ero, uncensored, patch, freeware, official, vns.id, vns.title, producers.name",
            "results": 10
        });
        let resp = client
            .post("https://api.vndb.org/kana/release")
            .header(CONTENT_TYPE, "application/json")
            .json(&payload)
            .send()?;

        {
            let body: Value = resp.error_for_status()?.json()?;
            if let Some(first) = body
                .get("results")
                .and_then(|r| r.as_array())
                .and_then(|a| a.first())
            {
                if let Some(vn) = first
                    .get("vns")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                {
                    vn_id = vn.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    vn_title = vn
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown VN")
                        .to_string();
                    let steam_has_ero = first.get("has_ero").and_then(|v| v.as_bool()).unwrap_or(false);
                    let steam_uncensored = first.get("uncensored").and_then(|v| v.as_bool()).unwrap_or(false);
                    steam_release_censored = !steam_has_ero || !steam_uncensored;
                }
            }
        }
    }

    // Fallback to title search on /kana/vn for non-Steam / DLsite / physical VN releases (e.g. Kamidori).
    if vn_id.is_empty() {
        if let Some(raw_title) = title_hint.map(str::trim).filter(|s| s.len() >= 2) {
            let cleaned = clean_patch_title(raw_title);
            let vn_payload = serde_json::json!({
                "filters": ["search", "=", cleaned],
                "fields": "id, title",
                "results": 5
            });
            let resp = client
                .post("https://api.vndb.org/kana/vn")
                .header(CONTENT_TYPE, "application/json")
                .json(&vn_payload)
                .send()?;
            if resp.status().is_success() {
                let body: Value = resp.json()?;
                if let Some(first) = body
                    .get("results")
                    .and_then(|r| r.as_array())
                    .and_then(|a| a.first())
                {
                    vn_id = first.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    vn_title = first
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(raw_title)
                        .to_string();
                }
            }
        }
    }

    if vn_id.is_empty() {
        return Ok(None);
    }

    // Fetch all English 18+ restoration patches, English fan-translation patches, and 18+ releases for this VN.
    let rel_payload = serde_json::json!({
        "filters": ["and", ["vn", "=", ["id", "=", vn_id]], ["lang", "=", "en"]],
        "fields": "id, title, minage, has_ero, uncensored, patch, freeware, official, languages.lang, producers.name, extlinks.url, extlinks.label",
        "results": 50
    });
    let rel_resp = client
        .post("https://api.vndb.org/kana/release")
        .header(CONTENT_TYPE, "application/json")
        .json(&rel_payload)
        .send()?;

    let mut adult_releases = Vec::new();
    {
        let rel_body: Value = rel_resp.error_for_status()?.json()?;
        if let Some(results) = rel_body.get("results").and_then(|r| r.as_array()) {
            for r in results {
                let is_patch = r.get("patch").and_then(|v| v.as_bool()).unwrap_or(false);
                let official = r.get("official").and_then(|v| v.as_bool()).unwrap_or(false);
                let has_ero = r.get("has_ero").and_then(|v| v.as_bool()).unwrap_or(false);
                let minage = r.get("minage").and_then(|v| v.as_u64()).map(|n| n as u32);
                let languages: Vec<String> = r
                    .get("languages")
                    .and_then(|l| l.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.get("lang").and_then(|s| s.as_str()).map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                // English is also the release language of many restoration-only patches.
                let title = r.get("title").and_then(Value::as_str).unwrap_or_default();
                let is_fan_translation = is_patch && !official
                    && languages.iter().any(|l| l == "en")
                    && is_translation_title(title);
                if !is_patch && !has_ero && minage.unwrap_or(0) < 18 {
                    continue;
                }
                let producers = r
                    .get("producers")
                    .and_then(|p| p.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                // Prefer direct GitHub / archive / patch download links over generic forum links.
                let official_url = r
                    .get("extlinks")
                    .and_then(|e| e.as_array())
                    .and_then(|arr| {
                        arr.iter()
                            .filter_map(|l| l.get("url").and_then(|u| u.as_str()))
                            .min_by_key(|u| {
                                let lo = u.to_ascii_lowercase();
                                if lo.contains("github.com")
                                    || lo.contains("archive.org")
                                    || lo.contains("seiha.org")
                                    || lo.ends_with(".zip")
                                    || lo.ends_with(".7z")
                                    || lo.contains("patch.moe")
                                {
                                    0
                                } else if lo.contains("kagura")
                                    || lo.contains("shiravune")
                                    || lo.contains("jast")
                                    || lo.contains("nekonyan")
                                    || lo.contains("mangagamer")
                                {
                                    1
                                } else {
                                    2
                                }
                            })
                            .map(String::from)
                    });

                adult_releases.push(VndbReleaseInfo {
                    id: r.get("id").and_then(|v| v.as_str()).unwrap_or("").into(),
                    title: r.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
                    is_patch,
                    official,
                    is_fan_translation,
                    languages,
                    freeware: r.get("freeware").and_then(|v| v.as_bool()).unwrap_or(false),
                    minage,
                    has_ero,
                    uncensored: r.get("uncensored").and_then(|v| v.as_bool()),
                    producers,
                    official_url,
                });
            }
        }
    }

    // Prioritize patches first (official patches, then fan 18+ / English translation patches),
    // followed by full official uncensored 18+ releases.
    adult_releases.sort_by_key(|r| {
        let tier = match (r.official, r.is_patch, r.uncensored.unwrap_or(false)) {
            (true, true, _) => 0,
            (false, true, _) => 1,
            (true, false, true) => 2,
            (true, false, false) => 3,
            (false, false, _) => 4,
        };
        (tier, r.official_url.is_none(), r.title.clone())
    });

    Ok(Some(VndbPatchHint {
        steam_appid: steam_appid.unwrap_or(0),
        vn_id,
        vn_title,
        steam_release_censored,
        adult_releases,
    }))
}

// ============================================================================
// Internet Archive (archive.org) Patch, Append Disk & Fan-TL Discovery
// ============================================================================

const ARCHIVE_PATCH_EXTS: &[&str] = &[
    ".exe", ".xp3", ".pac", ".arc", ".dll", ".ips",
    ".bps", ".xdelta",
];

const ARCHIVE_PATCH_KEYWORDS: &[&str] = &[
    "patch",
    "append",
    "_ap",
    "ap0",
    "ap1",
    "ap2",
    "_200",
    "v2.0",
    "ver2",
    "update",
    "english",
    "_en",
    "en_",
    "tl",
    "translat",
    "restor",
    "uncensor",
    "18+",
    "r18",
    "dlc",
    "seiha",
    "fix",
    "104",
];

/// Classify an archive.org file path into (PatchCategory, install_order, is_exe_installer, locale_hint).
/// Install order ensures base updates -> Append 1 -> Append 2 -> Append 2.0 -> 18+ Restoration -> English TL last.
pub fn classify_archive_file(
    file_path: &str,
    item_title: &str,
) -> (PatchCategory, u8, bool, Option<String>) {
    let lo = file_path.to_ascii_lowercase();
    let fname = file_path
        .rsplit('/')
        .next()
        .unwrap_or(file_path)
        .to_ascii_lowercase();
    let title_lo = item_title.to_ascii_lowercase();
    let is_exe = fname.ends_with(".exe");

    let is_english_tl = lo.contains("english")
        || lo.contains("translat")
        || lo.contains("seiha")
        || fname.contains("_en.")
        || fname.contains("en_patch")
        || fname.contains("_tl")
        || fname.contains("tl_")
        || lo.contains("/tl/");

    let is_append = lo.contains("append")
        || fname.contains("_ap")
        || fname.contains("ap01")
        || fname.contains("ap02")
        || fname.contains("_200")
        || fname.contains("hanna");

    let is_adult = lo.contains("adultpatch") || lo.contains("adult patch") || lo.contains("adult_patch") || lo.contains("18+")
        || lo.contains("r18")
        || lo.contains("uncensor")
        || lo.contains("restor")
        || lo.contains("h-scene")
        || lo.contains("eropatch");

    let is_base_update = fname.contains("update")
        || fname.contains("104")
        || fname.contains("ver1")
        || fname.contains("v1.0");

    let (category, install_order) = if is_english_tl && is_adult {
        (PatchCategory::AdultAndEnglishTl, 6)
    } else if is_english_tl {
        (PatchCategory::EnglishTranslation, 6)
    } else if is_append {
        let order = if fname.contains("ap01") || fname.contains("ap1") || fname.contains("append1") || fname.contains("append_1") {
            2
        } else if fname.contains("ap02") || fname.contains("ap2") || fname.contains("append2") || fname.contains("hanna") {
            3
        } else if fname.contains("_200") || fname.contains("2.0") || fname.contains("ap03") {
            4
        } else {
            3
        };
        (PatchCategory::AppendDisk, order)
    } else if is_adult {
        (PatchCategory::Adult18, 5)
    } else if is_base_update {
        (PatchCategory::Restoration, 1)
    } else if title_lo.contains("tl") || title_lo.contains("english") {
        (PatchCategory::EnglishTranslation, 6)
    } else {
        (PatchCategory::Restoration, 4)
    };

    let locale_hint = if is_exe {
        Some("LANG=ja_JP.UTF-8 LC_ALL=ja_JP.UTF-8".to_string())
    } else {
        None
    };

    (category, install_order, is_exe, locale_hint)
}

pub(crate) fn encode_archive_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            let mut out = String::with_capacity(seg.len());
            for b in seg.as_bytes() {
                match *b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        out.push(*b as char);
                    }
                    _ => {
                        out.push_str(&format!("%{:02X}", b));
                    }
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn filter_archive_item_files(
    item_id: &str,
    item_title: &str,
    files: &[Value],
) -> Vec<ArchiveOrgPatchFile> {
    let title_lo = item_title.to_ascii_lowercase();
    let title_is_patch_pack = title_lo.contains("patch")
        || title_lo.contains("append")
        || title_lo.contains("translation")
        || title_lo.contains("tl ");

    let sidecars: std::collections::HashMap<_, _> = files.iter()
        .filter_map(|f| f["name"].as_str())
        .filter(|name| name.to_ascii_lowercase().ends_with(".sha256"))
        .map(|name| (name.to_ascii_lowercase(), name)).collect();
    let mut out = Vec::new();
    for f in files {
        let Some(name) = f.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let lo = name.to_ascii_lowercase();
        let fname = name.rsplit('/').next().unwrap_or(name);
        let fname_lo = fname.to_ascii_lowercase();

        // Skip Internet Archive metadata, macOS resource forks, readmes, thumbnails, and torrents.
        if fname_lo.starts_with('.')
            || fname_lo.ends_with("_meta.xml")
            || fname_lo.ends_with("_files.xml")
            || fname_lo.ends_with(".sqlite")
            || fname_lo.ends_with(".torrent")
        {
            continue;
        }
        if !crate::formats::archive(&fname_lo) && !ARCHIVE_PATCH_EXTS.iter().any(|ext| fname_lo.ends_with(ext)) {
            continue;
        }

        let size_bytes = f
            .get("size")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            });

        let has_patch_kw = ARCHIVE_PATCH_KEYWORDS.iter().any(|kw| lo.contains(kw));
        if !has_patch_kw && !title_is_patch_pack {
            continue;
        }

        // Guard against full base-game rips/ISOs (>1.5 GiB) unless explicitly in a patch/append folder.
        if let Some(sz) = size_bytes {
            let in_patch_dir = lo.contains("patch") || lo.contains("append");
            if sz > 1_500_000_000 && !in_patch_dir {
                continue;
            }
        }

        let (category, install_order, is_exe_installer, locale_hint) =
            classify_archive_file(name, item_title);
        let download_url = format!(
            "https://archive.org/download/{}/{}",
            encode_archive_path(item_id),
            encode_archive_path(name)
        );

        let checksum_path = sidecars.get(&format!("{lo}.sha256")).map(|path| path.to_string());
        out.push(ArchiveOrgPatchFile {
            checksum_path,
            item_id: item_id.to_string(),
            item_title: item_title.to_string(),
            file_path: name.to_string(),
            file_name: fname.to_string(),
            download_url,
            size_bytes,
            category,
            install_order,
            is_exe_installer,
            locale_hint,
        });
    }

    out.sort_by(|a, b| {
        a.install_order
            .cmp(&b.install_order)
            .then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
    });
    out
}

/// Search Internet Archive (`archive.org`) for patches, append disks, updates, and English fan
/// translations matching a game title or explicit `archive.org/details/<id>` URL/identifier.
pub fn search_archive_org_patches(
    query: &str,
    max_items: usize,
) -> Result<ArchiveOrgSearchResult> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(PatchVaultError::InvalidInput(
            "Archive.org search query cannot be empty".into(),
        ));
    }

    let client = Client::builder().user_agent(HTTP_USER_AGENT).timeout(Duration::from_secs(5)).build()?;

    // Direct support for pasting an archive.org/details/<identifier> URL directly into the search bar.
    if trimmed.contains("archive.org/details/") {
        if let Ok(parsed) = url::Url::parse(trimmed) {
            let segs: Vec<&str> = parsed
                .path_segments()
                .map(|c| c.filter(|s| !s.is_empty()).collect())
                .unwrap_or_default();
            if matches!(parsed.host_str(),Some("archive.org"|"www.archive.org")) && segs.len() >= 2 && segs[0] == "details" {
                let item_id = segs[1];
                let meta_url = format!("https://archive.org/metadata/{item_id}");
                let resp = client.get(&meta_url).send()?;
                if resp.status().is_success() {
                    let body: Value = resp.json()?;
                    let title = body
                        .pointer("/metadata/title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(item_id)
                        .to_string();
                    let files = body
                        .get("files")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let patches = filter_archive_item_files(item_id, &title, &files);
                    return Ok(ArchiveOrgSearchResult {
                        query: trimmed.to_string(),
                        items_checked: 1,
                        patches,
                    });
                }
            }
        }
    }

    let clean_q = clean_patch_title(trimmed);
    // Filter before pagination so soundtracks and videos cannot crowd out patches.
    let terms=clean_q.split(|c:char|!c.is_alphanumeric()).filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" ");
    if terms.is_empty(){return Err(PatchVaultError::InvalidInput("Enter a game title".into()))}
    let query = format!("({terms}) AND mediatype:(software OR data OR texts)");
    let search_url = url::Url::parse_with_params(
        "https://archive.org/advancedsearch.php",
        &[
            ("q", query.as_str()),
            ("fl[]", "identifier"),
            ("fl[]", "title"),
            ("fl[]", "mediatype"),
            ("rows", "100"),
            ("output", "json"),
        ],
    )?;

    let resp = client.get(search_url).send()?.error_for_status()?;
    let body: Value = resp.json()?;
    let docs = body
        .pointer("/response/docs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    // Prefer software & data items (skip box-art image scans, wikis, movies, audio).
    let mut candidates: Vec<(String, String)> = Vec::new();
    for doc in docs {
        let media = doc
            .get("mediatype")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if media != "software" && media != "data" && media != "texts" {
            continue;
        }
        let Some(id) = doc.get("identifier").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = doc
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(id)
            .to_string();
        candidates.push((id.to_string(), title));
    }

    // Prioritize items whose title mentions patch / append / TL / English / exact query first.
    let q_norm = normalize_title(&clean_q);
    candidates.sort_by_key(|(id, title)| {
        let t_lo = title.to_ascii_lowercase();
        let has_exact = !q_norm.is_empty() && normalize_title(title).contains(&q_norm);
        let has_patch_hint = t_lo.contains("patch")
            || t_lo.contains("append")
            || t_lo.contains("tl")
            || t_lo.contains("english");
        (!has_exact, !has_patch_hint, id.len())
    });

    let had_candidates = !candidates.is_empty();
    let limit = max_items.clamp(1, 8);
    let mut all_patches = Vec::new();
    let mut items_checked = 0usize;
    let started = std::time::Instant::now();

    for (item_id, item_title) in candidates.into_iter().take(limit) {
        if started.elapsed().as_secs() >= 5 { break; }
        let files_url = format!(
            "https://archive.org/metadata/{}/files",
            encode_archive_path(&item_id)
        );
        let Ok(fresp) = client.get(&files_url).send() else {
            continue;
        };
        if !fresp.status().is_success() {
            continue;
        }
        let Ok(fbody) = fresp.json::<Value>() else {
            continue;
        };
        let Some(files) = fbody.get("result").and_then(|v| v.as_array()) else {
            continue;
        };
        items_checked += 1;
        let mut found = filter_archive_item_files(&item_id, &item_title, files);
        all_patches.append(&mut found);
    }

    if had_candidates && items_checked == 0 {
        return Err(PatchVaultError::Archive("Archive metadata unavailable. Retry later.".into()));
    }
    all_patches.sort_by(|a, b| {
        a.install_order
            .cmp(&b.install_order)
            .then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
    });

    Ok(ArchiveOrgSearchResult {
        query: trimmed.to_string(),
        items_checked,
        patches: all_patches,
    })
}

pub fn clean_patch_title(title: &str) -> String {
    let mut cleaned = title.to_string();
    for suffix in [
        " - 18+ DLC",
        " 18+ DLC",
        " - 18+ Patch",
        " 18+ Patch",
        " - Uncensored Patch",
        " Uncensored Patch",
        " - Restoration Patch",
        " Restoration Patch",
        " - English Patch",
        " English Patch",
        " - English Fan Translation",
        " English Fan Translation",
        " Fan Translation",
        " (Steam Patch)",
        " Steam Patch",
        " - Patch",
    ] {
        if let Some(pos) = cleaned
            .to_ascii_lowercase()
            .strip_suffix(&suffix.to_ascii_lowercase()).map(str::len)
        {
            cleaned.truncate(pos);
        }
    }
    cleaned.trim().to_string()
}

pub fn normalize_title(s: &str) -> String {
    clean_patch_title(s)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub fn match_steam_appid_by_title(product_name: &str, owned_games: &[SteamGame]) -> Option<u32> {
    let needle = normalize_title(product_name);
    if needle.chars().count() < 2 {
        return None;
    }
    // Substring matches can bind a sequel or special edition to the base game.
    let mut matches = owned_games.iter().filter(|g| normalize_title(&g.name) == needle);
    let game = matches.next()?;
    matches.next().is_none().then_some(game.appid)
}

fn simple_hash(s: &str) -> u64 {
    let mut h: u64 = 14695981039346656037;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_publisher_and_github_urls() {
        let kagura = resolve_patch_url(
            "https://kagurafan.com/downloads/example_patch.zip",
            Some(12345),
            Some("Example RPG"),
        )
        .unwrap();
        assert_eq!(kagura.source_kind, PatchSourceKind::KaguraGames);
        assert_eq!(kagura.publisher, "Kagura Games");

        let gh = resolve_patch_url("https://github.com/domainus/my-vn-patch", Some(999), None)
            .unwrap();
        assert_eq!(gh.source_kind, PatchSourceKind::GithubRepo);
        assert!(matches!(
            gh.download,
            PatchDownload::GithubRelease { ref owner, ref repo, .. }
                if owner == "domainus" && repo == "my-vn-patch"
        ));

        let dll = resolve_patch_url(
            "https://example.com/releases/version.dll",
            Some(555),
            Some("Proxy Hook Game"),
        )
        .unwrap();
        assert_eq!(dll.install_rules.dll_overrides, vec!["version=n,b"]);
    }

    #[test]
    fn matches_jast_product_title_to_owned_steam_game() {
        let games = vec![SteamGame {
            appid: 245990,
            name: "Saya no Uta ~ The Song of Saya".into(),
            install_dir: "Saya".into(),
            install_path: "/games/Saya".into(),
            library_path: "/games".into(),
            buildid: None,
            dlsite_id: None,
            size_on_disk: 0,
            installed_patches: vec![],
            available_patches: vec![],
        }];
        assert_eq!(
            match_steam_appid_by_title("Saya no Uta ~ The Song of Saya - 18+ DLC", &games),
            Some(245990)
        );
    }

    #[test]
    fn title_matching_keeps_editions_and_scripts() {
        assert_ne!(normalize_title("Moon 18+ Patch Extra 2"),normalize_title("Moon"));
        assert_ne!(normalize_title("青空 2"),normalize_title("星空 2"));
        assert_eq!(normalize_title("青空 - English Patch"),"青空");
        let impostor=resolve_patch_url("https://jastusa.com.example.org/test.zip",None,None).unwrap();
        assert_eq!(impostor.source_kind, PatchSourceKind::DirectUrl);
    }

    #[test]
    fn distinguishes_restoration_from_translation() {
        assert!(!is_translation_title("Baldr Sky 18+ Restoration Patch"));
        assert!(is_translation_title("Kamidori English Patch"));
        assert!(is_translation_title("English Fan Translation"));
    }

    #[test]
    fn classifies_and_orders_archive_org_kamidori_append_disks() {
        let mock_files = vec![
            serde_json::json!({"name": "Kamidori/Patches/.DS_Store", "size": "6148"}),
            serde_json::json!({"name": "Kamidori/Patches/English Patch/Kamidori English 1_0.exe", "size": "28305101"}),
            serde_json::json!({"name": "Kamidori/Patches/English Patch/readme.txt", "size": "1055"}),
            serde_json::json!({"name": "Kamidori/Patches/Game Patches/kami_200.exe", "size": "109845222"}),
            serde_json::json!({"name": "Kamidori/Patches/Game Patches/kami_ap01.exe", "size": "209829163"}),
            serde_json::json!({"name": "Kamidori/Patches/Game Patches/kami_ap02.exe", "size": "44146117"}),
            serde_json::json!({"name": "KAMIDORI_meta.xml", "size": "1234"}),
        ];
        let results = filter_archive_item_files(
            "KAMIDORI",
            "[Eushully PC] Kamidori Alchemy Meister [J-E TL 1.0]",
            &mock_files,
        );
        assert_eq!(results.len(), 4);
        assert_eq!(results[0].file_name, "kami_ap01.exe");
        assert_eq!(results[0].category, PatchCategory::AppendDisk);
        assert_eq!(
            results[0].download_url,
            "https://archive.org/download/KAMIDORI/Kamidori/Patches/Game%20Patches/kami_ap01.exe"
        );
        assert!(results[0].is_exe_installer);
        assert_eq!(
            results[0].locale_hint.as_deref(),
            Some("LANG=ja_JP.UTF-8 LC_ALL=ja_JP.UTF-8")
        );

        assert_eq!(results[1].file_name, "kami_ap02.exe");
        assert_eq!(results[1].category, PatchCategory::AppendDisk);

        assert_eq!(results[2].file_name, "kami_200.exe");
        assert_eq!(results[2].category, PatchCategory::AppendDisk);

        // English patch is always ordered last after all append disks.
        assert_eq!(results[3].file_name, "Kamidori English 1_0.exe");
        assert_eq!(results[3].category, PatchCategory::EnglishTranslation);

        let resolved = resolve_patch_url(
            "https://archive.org/download/KAMIDORI/Kamidori/Patches/Game%20Patches/kami_ap01.exe",
            None,
            Some("Kamidori Alchemy Meister"),
        )
        .unwrap();
        assert_eq!(resolved.source_kind, PatchSourceKind::ArchiveOrg);
        assert_eq!(resolved.category, Some(PatchCategory::AppendDisk));
        assert!(resolved
            .install_rules
            .launch_options_hint
            .as_deref()
            .unwrap_or("")
            .contains("ja_JP.UTF-8"));
    }
}

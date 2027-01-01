mod github;
mod catalog;
mod community;
mod config;
mod discovery;
mod downloads;
mod detection;
mod formats;
mod fakku;
mod error;
mod installer;
mod kagura;
mod models;
mod publishers;
mod python_setup;
mod steam;
mod store;
#[cfg(target_os = "macos")]
mod notproton;
mod unifideck;
mod shiravune;
mod nekonyan;

use crate::catalog::refresh_all_sources;
use crate::config::Storage;
use crate::error::{PatchVaultError, Result};
use crate::installer::{
    check_patch_update, install_patch, uninstall_patch, update_installed_patch,
};
use crate::models::{
    AccountProvider, BatchUpdateItem, CoreStatus, FeedSubscription, GithubRepoSource,
    GithubUserSource, InstallRules, PatchDownload, PatchEntry, PatchSourceKind, PatchUpdateInfo,
    PatchVaultConfig, SteamGame, StoredAccount,
};
use crate::publishers::{
    jast_login, lookup_vndb_for_game, resolve_patch_url, search_archive_org_patches,
};
use crate::steam::{detect_steam_root, scan_installed_games};
use chrono::Utc;
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "patchvault-core", version, about = "Shared PatchVault core for Decky Loader and Millennium")]
struct Cli {
    /// Override Steam installation directory
    #[arg(long)]
    steam_root: Option<String>,

    /// Override PatchVault data directory
    #[arg(long)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Unified JSON-RPC mode for Decky (Python) and Millennium (Lua) plugins
    Rpc {
        /// Path to JSON request file (reads stdin if omitted)
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// Show status summary
    Status,
    /// Scan local Steam libraries for owned games and installed/available patches
    ScanLibrary,
    /// Refresh subscribed JSON feeds, GitHub sources, and signed-in accounts
    RefreshCatalog,
    /// Install a catalog patch by ID into an owned Steam game
    Install {
        #[arg(long)]
        appid: u32,
        #[arg(long)]
        patch_id: String,
    },
    /// Install a local archive or folder into an owned Steam game
    InstallLocal {
        #[arg(long)]
        appid: u32,
        #[arg(long)]
        path: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Uninstall a tracked patch and restore backed-up original files
    Uninstall {
        #[arg(long)]
        appid: u32,
        #[arg(long)]
        patch_id: String,
    },
    /// Check all installed patches for newer versions (catalog feeds, GitHub, JAST, URLs, local)
    CheckUpdates {
        #[arg(long)]
        appid: Option<u32>,
    },
    /// Update one installed patch to its latest version
    Update {
        #[arg(long)]
        appid: u32,
        #[arg(long)]
        patch_id: String,
    },
    /// Update all installed patches that have newer versions available
    UpdateAll,
    /// Sign into JAST USA with email and password (stores JWT + refresh token only)
    LoginJast {
        #[arg(long)]
        email: String,
        #[arg(long)]
        password: String,
    },
    /// Lookup VNDB 18+ & English fan-translation metadata for a Steam AppID or title
    LookupVndb {
        #[arg(long)]
        appid: Option<u32>,
        #[arg(long)]
        title: Option<String>,
    },
    /// Search Internet Archive (archive.org) for patches, append disks, and English fan translations
    SearchArchive {
        #[arg(long)]
        query: String,
        #[arg(long, default_value_t = 5)]
        max_items: usize,
    },
}

#[derive(Debug, Deserialize)]
struct RpcRequest {
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct RpcResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn main() {
    let cli = Cli::parse();
    let response = match run_cli(cli) {
        Ok(val) => RpcResponse {
            ok: true,
            result: Some(val),
            error: None,
        },
        Err(err) => RpcResponse {
            ok: false,
            result: None,
            error: Some(err.to_string()),
        },
    };
    println!(
        "{}",
        serde_json::to_string(&response).unwrap_or_else(|_| r#"{"ok":false,"error":"serialization error"}"#.into())
    );
    if !response.ok {
        std::process::exit(1);
    }
}

fn run_cli(cli: Cli) -> Result<Value> {
    let storage = Storage::new(cli.data_dir)?;
    let steam_override = cli.steam_root.as_deref();

    match cli.command {
        Commands::Rpc { input } => {
            let raw = match input {
                Some(path) => std::fs::read_to_string(path)?,
                None => {
                    let mut buf = String::new();
                    std::io::stdin().read_to_string(&mut buf)?;
                    buf
                }
            };
            let req: RpcRequest = serde_json::from_str(&raw)?;
            dispatch_rpc(&storage, steam_override, &req.method, req.params)
        }
        Commands::Status => dispatch_rpc(&storage, steam_override, "status", Value::Null),
        Commands::ScanLibrary => dispatch_rpc(&storage, steam_override, "scan_library", Value::Null),
        Commands::RefreshCatalog => {
            dispatch_rpc(&storage, steam_override, "refresh_catalog", Value::Null)
        }
        Commands::Install { appid, patch_id } => dispatch_rpc(
            &storage,
            steam_override,
            "install_patch",
            json!({ "appid": appid, "patch_id": patch_id }),
        ),
        Commands::InstallLocal { appid, path, name } => dispatch_rpc(
            &storage,
            steam_override,
            "install_local",
            json!({ "appid": appid, "path": path, "name": name }),
        ),
        Commands::Uninstall { appid, patch_id } => dispatch_rpc(
            &storage,
            steam_override,
            "uninstall_patch",
            json!({ "appid": appid, "patch_id": patch_id }),
        ),
        Commands::CheckUpdates { appid } => dispatch_rpc(
            &storage,
            steam_override,
            "check_updates",
            json!({ "appid": appid }),
        ),
        Commands::Update { appid, patch_id } => dispatch_rpc(
            &storage,
            steam_override,
            "update_patch",
            json!({ "appid": appid, "patch_id": patch_id }),
        ),
        Commands::UpdateAll => {
            dispatch_rpc(&storage, steam_override, "update_all_patches", Value::Null)
        }
        Commands::LoginJast { email, password } => dispatch_rpc(
            &storage,
            steam_override,
            "account_login_jast",
            json!({ "email": email, "password": password }),
        ),
        Commands::LookupVndb { appid, title } => dispatch_rpc(
            &storage,
            steam_override,
            "lookup_vndb",
            json!({ "appid": appid, "title": title }),
        ),
        Commands::SearchArchive { query, max_items } => dispatch_rpc(
            &storage,
            steam_override,
            "search_archive_org",
            json!({ "query": query, "max_items": max_items }),
        ),
    }
}

fn resolve_games(storage: &Storage, steam_override: Option<&str>) -> Result<(Option<PathBuf>, Vec<SteamGame>)> {
    let cfg = storage.load_config()?;
    let root = detect_steam_root(steam_override.or(cfg.steam_root_override.as_deref()));
    let mut games = match &root {
        Some(r) => scan_installed_games(r)?,
        None => Vec::new(),
    };
    let catalog = storage.load_catalog_cache()?;
    for g in &mut games {
        g.available_patches = catalog
            .patches
            .iter()
            .filter(|p| p.steam_appid == Some(g.appid) && !p.tags.iter().any(|t|t=="custom-setup"))
            .cloned()
            .collect();
        // Fast offline check against cached catalog so UI immediately flags known updates.
        for inst in &mut g.installed_patches {
            if matches!(inst.receipt.download, Some(PatchDownload::GithubRelease { .. })) {
                continue;
            }
            if let Some(cat) = catalog.patches.iter().find(|p| p.id == inst.receipt.patch_id) {
                let ver_changed = !cat.version.is_empty()
                    && cat.version != "latest"
                    && cat.version != inst.receipt.version;
                let sha_changed = match (&cat.sha256, &inst.receipt.payload_sha256) {
                    (Some(n), Some(o)) if !n.is_empty() => !n.eq_ignore_ascii_case(o),
                    _ => false,
                };
                if ver_changed || sha_changed {
                    inst.update_available = true;
                    inst.latest_version = Some(cat.version.clone());
                }
            }
        }
    }
    Ok((root, games))
}

fn dispatch_rpc(
    storage: &Storage,
    steam_override: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value> {
    match method {
        "plugin_releases" => github::plugin_releases(storage),
        "status" => {
            let (root, games) = resolve_games(storage, steam_override)?;
            let catalog = storage.load_catalog_cache()?;
            let installed_count: usize = games.iter().map(|g| g.installed_patches.len()).sum();
            let accounts = storage.list_account_summaries()?;
            let status = CoreStatus {
                version: env!("CARGO_PKG_VERSION").into(),
                steam_root: root.map(|p| p.to_string_lossy().to_string()),
                data_dir: storage.data_dir.to_string_lossy().to_string(),
                owned_games_count: games.len(),
                catalog_patches_count: catalog.patches.len(),
                installed_patches_count: installed_count,
                signed_in_accounts: accounts,
                catalog_refreshed_at: catalog.refreshed_at,
            };
            Ok(serde_json::to_value(status)?)
        }

        "scan_library" => {
            let (_, games) = resolve_games(storage, steam_override)?;
            let catalog = storage.load_catalog_cache()?;
            // Also return unbound patches (e.g. JAST account patches or personal GitHub patches without steam_appid)
            let unbound_patches: Vec<PatchEntry> = catalog
                .patches
                .into_iter()
                .filter(|p| p.steam_appid.is_none() && !community::requires_game_match(p) && !p.tags.iter().any(|t| t == "custom-setup"))
                .collect();
            Ok(json!({
                "games": games,
                "unbound_patches": unbound_patches,
            }))
        }

        "refresh_catalog" => {
            let cfg = storage.load_config()?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let cached = refresh_all_sources(storage, &cfg, &games)?;
            Ok(serde_json::to_value(cached)?)
        }

        "list_patches" => {
            let catalog = storage.load_catalog_cache()?;
            let appid_filter = params.get("appid").and_then(|v| v.as_u64()).map(|n| n as u32);
            let patches: Vec<PatchEntry> = catalog
                .patches
                .into_iter()
                .filter(|p| appid_filter.map(|id| p.steam_appid == Some(id)).unwrap_or(true))
                .collect();
            Ok(json!({
                "refreshed_at": catalog.refreshed_at,
                "patches": patches,
                "warnings": catalog.warnings,
            }))
        }

        "discover_patches" => {
            let appid = req_u32(&params, "appid")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games.iter().find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound(format!("Steam game {appid} not found")))?;
            let refresh = params["refresh"].as_bool().unwrap_or(false);
            let mut report = discovery::discover(storage, game, refresh)?;
            let (detected, conflict) = detection::inspect(storage, game, &mut report);
            let mut response = serde_json::to_value(&report)?;
            if !detected && !conflict && game.installed_patches.is_empty()
                && report.portals.iter().any(|p| p.publisher == "Kagura Games")
            {
                let title = report.kagura_title.as_deref().unwrap_or(&game.name);
                if let Some(patch) = report.kagura.as_ref().and_then(|r| r.patch(appid, title)) {
                    response["kagura_release"] = json!({
                        "name": patch.patch_name, "size": patch.size_bytes,
                        "requires_dlc": appid == 1269810,
                    });
                }
                response["kagura_downloads"] = json!(downloads::kagura(appid, title).unwrap_or_default());
            }
            response["detected"] = json!(detected);
            response["local_conflict"] = json!(conflict);
            Ok(response)
        }

        "install_patch" => {
            let appid = req_u32(&params, "appid")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games
                .iter()
                .find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound(format!("Steam game {appid} not found")))?;

            // Either full inline `patch` object or `patch_id` from cached catalog.
            let patch: PatchEntry = if let Some(inline) = params.get("patch").filter(|v| v.is_object()) {
                serde_json::from_value(inline.clone())?
            } else {
                let patch_id = req_str(&params, "patch_id")?;
                if patch_id.starts_with("fakku-") || patch_id.starts_with("auto-") || patch_id.starts_with("nekonyan-") || patch_id.starts_with("shiravune-url-") {
                    discovery::select(storage, game, &patch_id)?
                } else {
                    let discovered = discovery::select(storage, game, &patch_id);
                    discovered.or_else(|expired| {
                        storage.load_catalog_cache()?.patches.into_iter().find(|p| {
                            p.id == patch_id && (p.steam_appid == Some(appid)
                                || !community::requires_game_match(p))
                        }).ok_or(expired)
                    })?
                }
            };

            let receipt = install_patch(storage, game, &patch)?;
            Ok(serde_json::to_value(receipt)?)
        }

        "recent_downloads" => Ok(serde_json::to_value(downloads::recent(params["since"].as_u64().unwrap_or_default())?)?),
        "install_local" => {
            let appid = req_u32(&params, "appid")?;
            let path = req_str(&params, "path")?;
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(|| {
                    PathBuf::from(&path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                });
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games
                .iter()
                .find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound(format!("Steam game {appid} not found")))?;

            let mut rules: InstallRules = params
                .get("install_rules")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();

            let archive = std::path::Path::new(&path);
            if rules.python_installer.is_none() {
                rules.python_installer = python_setup::local_entrypoint(archive)?;
            }
            let sha256 = rules.python_installer.as_ref()
                .map(|_| steam::sha256_file(archive)).transpose()?;
            let patch = PatchEntry {
                id: format!("local-{}-{}", appid, Utc::now().timestamp_micros()),
                steam_appid: Some(appid),
                game_title: game.name.clone(),
                patch_name: name,
                version: "local".into(),
                publisher: "Local Import".into(),
                source_kind: PatchSourceKind::LocalArchive,
                source_label: path.clone(),
                category: None,
                description: format!("Imported locally from {path}"),
                homepage: None,
                sha256,
                size_bytes: None,
                tags: vec!["local".into()],
                download: PatchDownload::LocalPath { path },
                install_rules: rules,
            };
            let receipt = install_patch(storage, game, &patch)?;
            Ok(serde_json::to_value(receipt)?)
        }

        "install_verified_kagura" => {
            let appid = req_u32(&params, "appid")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games.iter().find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound("Game unavailable".into()))?;
            if !game.installed_patches.is_empty() {
                return Err(PatchVaultError::InvalidInput("Review the existing patch first.".into()));
            }
            let mut report = discovery::discover(storage, game, false)?;
            if !report.portals.iter().any(|p| p.publisher == "Kagura Games")
                || detection::inspect(storage, game, &mut report) != (false, false)
            {
                return Err(PatchVaultError::InvalidInput("Review the publisher and existing files first.".into()));
            }
            let title = report.kagura_title.as_deref().unwrap_or(&game.name);
            let Some(patch) = report.kagura.as_ref().and_then(|r|r.patch(appid,title)) else {
                return Ok(Value::Null);
            };
            Ok(serde_json::to_value(install_patch(storage, game, &patch)?)?)
        }

        "install_url" => {
            let appid = req_u32(&params, "appid")?;
            let url = req_str(&params, "url")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games
                .iter()
                .find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound(format!("Steam game {appid} not found")))?;
            let patch = if url == shiravune::HOME {
                shiravune::resolve(game)?
            } else {
                resolve_patch_url(&url, Some(appid), Some(&game.name))?
            };
            let receipt = install_patch(storage, game, &patch)?;
            Ok(serde_json::to_value(receipt)?)
        }

        "launch_installer" => {
            let appid = req_u32(&params, "appid")?;
            let id = req_str(&params, "patch_id")?;
            let (root, games) = resolve_games(storage, steam_override)?;
            let game = games.iter().find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound("Game unavailable".into()))?;
            let waited = formats::launch(game, &id, root.as_deref(), &games, &storage.data_dir, params["manual"].as_bool().unwrap_or(false))?;
            if waited && storage.load_config()?.delete_verified_installers {
                installer::delete_verified_installer(game, &id)?;
            }
            Ok(json!(true))
        }

        "delete_installer" => {
            let appid = req_u32(&params, "appid")?;
            let id = req_str(&params, "patch_id")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games.iter().find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound("Game unavailable".into()))?;
            Ok(json!(installer::delete_verified_installer(game, &id)?))
        }

        "uninstall_patch" => {
            let appid = req_u32(&params, "appid")?;
            let patch_id = req_str(&params, "patch_id")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games
                .iter()
                .find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound(format!("Steam game {appid} not found")))?;
            let receipt = uninstall_patch(game, &patch_id)?;
            Ok(serde_json::to_value(receipt)?)
        }

        "check_updates" => {
            let appid_filter = params.get("appid").and_then(|v| v.as_u64()).map(|n| n as u32);
            let refresh_first = params
                .get("refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let (_, games) = resolve_games(storage, steam_override)?;
            let catalog = if refresh_first {
                let cfg = storage.load_config()?;
                refresh_all_sources(storage, &cfg, &games)
                    .unwrap_or_else(|_| storage.load_catalog_cache().unwrap_or_default())
            } else {
                storage.load_catalog_cache()?
            };
            let mut results: Vec<PatchUpdateInfo> = Vec::new();
            for game in &games {
                if let Some(target_id) = appid_filter {
                    if game.appid != target_id {
                        continue;
                    }
                }
                for inst in &game.installed_patches {
                    let mut check = check_patch_update(
                        storage,
                        game,
                        &inst.receipt,
                        &catalog.patches,
                    );
                    if !inst.modified_files.is_empty() {
                        installer::reconcile_update(storage, game, &inst.receipt, &mut check);
                    }
                    results.push(check);
                }
            }
            Ok(serde_json::to_value(results)?)
        }

        "update_patch" => {
            let appid = req_u32(&params, "appid")?;
            let patch_id = req_str(&params, "patch_id")?;
            let (_, games) = resolve_games(storage, steam_override)?;
            let game = games
                .iter()
                .find(|g| g.appid == appid)
                .ok_or_else(|| PatchVaultError::NotFound(format!("Steam game {appid} not found")))?;
            let catalog = storage.load_catalog_cache()?;
            let receipt = update_installed_patch(storage, game, &patch_id, &catalog.patches)?;
            Ok(serde_json::to_value(receipt)?)
        }

        "update_all_patches" => {
            let (_, games) = resolve_games(storage, steam_override)?;
            let cfg = storage.load_config()?;
            let catalog = refresh_all_sources(storage, &cfg, &games)
                .unwrap_or_else(|_| storage.load_catalog_cache().unwrap_or_default());
            let mut outcomes: Vec<BatchUpdateItem> = Vec::new();
            for game in &games {
                for inst in &game.installed_patches {
                    let check = check_patch_update(storage, game, &inst.receipt, &catalog.patches);
                    if !check.update_available {
                        continue;
                    }
                    match update_installed_patch(
                        storage,
                        game,
                        &inst.receipt.patch_id,
                        &catalog.patches,
                    ) {
                        Ok(receipt) => outcomes.push(BatchUpdateItem {
                            appid: game.appid,
                            patch_id: receipt.patch_id,
                            ok: true,
                            new_version: Some(receipt.version),
                            error: None,
                        }),
                        Err(err) => outcomes.push(BatchUpdateItem {
                            appid: game.appid,
                            patch_id: inst.receipt.patch_id.clone(),
                            ok: false,
                            new_version: None,
                            error: Some(err.to_string()),
                        }),
                    }
                }
            }
            Ok(serde_json::to_value(outcomes)?)
        }

        "resolve_url" => {
            let url = req_str(&params, "url")?;
            let appid = params.get("appid").and_then(|v| v.as_u64()).map(|n| n as u32);
            let title = params.get("game_title").and_then(|v| v.as_str());
            let entry = resolve_patch_url(&url, appid, title)?;
            Ok(serde_json::to_value(entry)?)
        }

        "lookup_vndb" => {
            let appid = params.get("appid").and_then(|v| v.as_u64()).map(|n| n as u32);
            let mut title = params
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            if title.is_none() {
                if let Some(id) = appid {
                    if let Ok((_, games)) = resolve_games(storage, steam_override) {
                        title = games.into_iter().find(|g| g.appid == id).map(|g| g.name);
                    }
                }
            }
            if appid.is_none() && title.is_none() {
                return Err(PatchVaultError::InvalidInput(
                    "Provide 'appid' or 'title' for lookup_vndb".into(),
                ));
            }
            let hint = lookup_vndb_for_game(appid, title.as_deref())?;
            Ok(serde_json::to_value(hint)?)
        }

        "search_archive_org" => {
            let query = req_str(&params, "query")?;
            let max_items = params
                .get("max_items")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(5);
            let result = search_archive_org_patches(&query, max_items)?;
            Ok(serde_json::to_value(result)?)
        }

        "sources_get" => {
            let cfg = storage.load_config()?;
            Ok(serde_json::to_value(cfg)?)
        }

        "sources_update" => {
            let cfg: PatchVaultConfig = serde_json::from_value(params)?;
            storage.save_config(&cfg)?;
            Ok(serde_json::to_value(cfg)?)
        }

        "add_feed" => {
            let mut cfg = storage.load_config()?;
            let name = req_str(&params, "name")?;
            let url = req_str(&params, "url")?;
            if !cfg.feeds.iter().any(|f| f.url == url) {
                cfg.feeds.push(FeedSubscription {
                    name,
                    url,
                    enabled: true,
                });
                storage.save_config(&cfg)?;
            }
            Ok(serde_json::to_value(cfg)?)
        }

        "add_github_user" => {
            let mut cfg = storage.load_config()?;
            let username = req_str(&params, "username")?;
            let topic = params
                .get("topic")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from);
            if !cfg.github_users.iter().any(|u| u.username.eq_ignore_ascii_case(&username)) {
                cfg.github_users.push(GithubUserSource {
                    username,
                    topic,
                    enabled: true,
                });
                storage.save_config(&cfg)?;
            }
            Ok(serde_json::to_value(cfg)?)
        }

        "add_github_repo" => {
            let mut cfg = storage.load_config()?;
            let owner = req_str(&params, "owner")?;
            let repo = req_str(&params, "repo")?;
            let steam_appid_override = params
                .get("steam_appid")
                .and_then(|v| v.as_u64())
                .map(|n| n as u32);
            if !cfg.github_repos.iter().any(|r| {
                r.owner.eq_ignore_ascii_case(&owner) && r.repo.eq_ignore_ascii_case(&repo)
            }) {
                cfg.github_repos.push(GithubRepoSource {
                    owner,
                    repo,
                    steam_appid_override,
                    enabled: true,
                });
                storage.save_config(&cfg)?;
            }
            Ok(serde_json::to_value(cfg)?)
        }

        "accounts_list" => {
            let summaries = storage.list_account_summaries()?;
            Ok(serde_json::to_value(summaries)?)
        }

        "account_login_jast" => {
            let email = req_str(&params, "email")?;
            let password = req_str(&params, "password")?;
            let account = jast_login(&email, &password)?;
            let summary = storage.upsert_account(account)?;
            Ok(serde_json::to_value(summary)?)
        }

        "account_save_session" => {
            let provider: AccountProvider = serde_json::from_value(
                params
                    .get("provider")
                    .cloned()
                    .ok_or_else(|| PatchVaultError::InvalidInput("Missing 'provider'".into()))?,
            )?;
            let label = params
                .get("label")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| provider.display_name())
                .to_string();
            let bearer_token = params
                .get("bearer_token")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from);
            let cookie_header = params
                .get("cookie_header")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from);
            if bearer_token.is_none() && cookie_header.is_none() {
                return Err(PatchVaultError::InvalidInput(
                    "Provide either bearer_token or cookie_header".into(),
                ));
            }
            let domains: Vec<String> = params
                .get("domains")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_else(|| provider.default_domains());

            let account = StoredAccount {
                provider,
                label,
                email: params.get("email").and_then(|v| v.as_str()).map(String::from),
                customer_id: None,
                bearer_token,
                refresh_token: None,
                cookie_header,
                domains,
                updated_at: Utc::now(),
            };
            let summary = storage.upsert_account(account)?;
            Ok(serde_json::to_value(summary)?)
        }

        "account_logout" => {
            let provider: AccountProvider = serde_json::from_value(
                params
                    .get("provider")
                    .cloned()
                    .ok_or_else(|| PatchVaultError::InvalidInput("Missing 'provider'".into()))?,
            )?;
            let label = params.get("label").and_then(|v| v.as_str());
            let removed = storage.remove_account(&provider, label)?;
            Ok(json!({ "removed": removed }))
        }

        other => Err(PatchVaultError::InvalidInput(format!(
            "Unknown RPC method: {other}"
        ))),
    }
}

fn req_str(params: &Value, key: &str) -> Result<String> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| PatchVaultError::InvalidInput(format!("Missing required field '{key}'")))
}

fn req_u32(params: &Value, key: &str) -> Result<u32> {
    params
        .get(key)
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| PatchVaultError::InvalidInput(format!("Missing required numeric field '{key}'")))
}

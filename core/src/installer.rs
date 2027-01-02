use crate::catalog::{fetch_github_repo_patch, resolve_github_release_asset};
use crate::config::Storage;
use crate::error::{PatchVaultError, Result};
use crate::models::{
    AccountProvider, GithubRepoSource, InstallReceipt, PatchDownload, PatchEntry, PatchUpdateInfo,
    SteamGame, TrackedFile,
};
use crate::publishers::{build_http_client, jast_generate_download_url};
use crate::steam::{backups_dir, receipts_dir, sanitize_id, sha256_file};
use chrono::Utc;
use flate2::read::GzDecoder;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, COOKIE, ETAG, LAST_MODIFIED};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use tar::Archive;
use walkdir::WalkDir;

/// Folders that are real game root subdirectories and must NOT be auto-stripped
/// when unpacking an archive whose single top-level directory matches them.
pub(crate) const PRESERVED_GAME_DIRS: &[&str] = &[
    "www",
    "game",
    "data",
    "bepinex",
    "audio",
    "img",
    "image",
    "images",
    "movie",
    "movies",
    "js",
    "fonts",
    "plugins",
    "mods",
    "patch",
    "patches",
    "script",
    "scripts",
    "scenario",
    "text",
    "tl",
    "translations",
    "localization",
    "locale",
    "lang",
    "voice",
    "se",
    "bgm",
    "cg",
    "system",
    "bin",
    "x64",
    "x86",
    "assets",
    "content",
    "streamingassets",
    "_patchvault_installers",
];

/// Install a PatchEntry into an owned SteamGame directory with full backup & receipt tracking.
pub fn install_patch(
    storage: &Storage,
    game: &SteamGame,
    patch: &PatchEntry,
) -> Result<InstallReceipt> {
    if patch.tags.iter().any(|t| t == "custom-setup") {
        return Err(PatchVaultError::InvalidInput("This release uses its own setup tool. Review its GitHub instructions.".into()));
    }
    let game_dir = PathBuf::from(&game.install_path);
    if !game_dir.exists() {
        return Err(PatchVaultError::NotFound(format!(
            "Game directory does not exist: {}",
            game_dir.display()
        )));
    }

    if patch
        .steam_appid
        .is_some_and(|id| id != 0 && id != game.appid)
    {
        return Err(PatchVaultError::InvalidInput(
            "Patch belongs to another game".into(),
        ));
    }
    let stage_root = storage.downloads_cache_dir().join(format!(
        "stage-{}-{}",
        sanitize_id(&patch.id),
        Utc::now().timestamp_millis()
    ));
    fs::create_dir_all(&stage_root)?;

    let res = acquire_payload(storage, patch, &stage_root).and_then(|payload| {
        install_patch_staged(payload, game, &game_dir, patch, &stage_root, false)
    });
    let _ = fs::remove_dir_all(&stage_root);
    res
}

#[derive(Debug, Default, Clone)]
struct AcquiredPayload {
    path: PathBuf,
    http_etag: Option<String>,
    http_last_modified: Option<String>,
    http_content_length: Option<u64>,
    resolved_version: Option<String>,
    resolved_download: Option<PatchDownload>,
}

fn newer_overlay(old: &InstallReceipt, patch: &PatchEntry) -> bool {
    let version = |v: &str| crate::github::version_numbers(v.strip_prefix('v').unwrap_or(v));
    old.detected
        && old.installer.is_none()
        && old.patch_id == patch.id
        && patch.sha256.as_ref().is_some_and(|hash| hash.len() == 64)
        && patch.tags.iter().any(|t| t == "github-zip")
        && patch.install_rules.python_installer.is_none()
        && version(&patch.version)
            .zip(version(&old.version))
            .is_some_and(|(new, old)| new > old)
        && matches!((&old.download, &patch.download),
            (Some(PatchDownload::GithubRelease { owner, repo, .. }),
             PatchDownload::GithubRelease { owner: o, repo: r, download_url: Some(url), .. })
            if owner == o && repo == r && url.starts_with(&format!("https://github.com/{owner}/{repo}/releases/download/"))
                && url.to_ascii_lowercase().ends_with(".zip"))
}

// Background checks only stage small, checksummed overlays. Never run setup or apply files.
pub fn reconcile_update(
    storage: &Storage,
    game: &SteamGame,
    old: &InstallReceipt,
    info: &mut PatchUpdateInfo,
) {
    let Some(patch) = &info.updated_patch else {
        return;
    };
    if !newer_overlay(old, patch) || !patch.size_bytes.is_some_and(|n| n <= 32 * 1024 * 1024) {
        return;
    }
    let cache = storage.downloads_cache_dir();
    if fs::create_dir_all(&cache).is_err() {
        return;
    }
    let Ok(stage) = tempfile::tempdir_in(cache) else {
        return;
    };
    let Ok(payload) = acquire_payload(storage, patch, stage.path()) else {
        return;
    };
    if let Ok(receipt) = install_patch_staged(
        payload,
        game,
        Path::new(&game.install_path),
        patch,
        stage.path(),
        true,
    ) {
        info.installed_version = receipt.version;
        info.update_available = false;
        info.reason = "Already installed. Verified files and updated tracking.".into();
        info.updated_patch = None;
    }
}

fn install_patch_staged(
    acquired: AcquiredPayload,
    game: &SteamGame,
    game_dir: &Path,
    patch: &PatchEntry,
    stage_root: &Path,
    verify_only: bool,
) -> Result<InstallReceipt> {
    if verify_only
        && !game
            .installed_patches
            .iter()
            .any(|i| newer_overlay(&i.receipt, patch))
    {
        return Err(PatchVaultError::InvalidInput(
            "Expected a GitHub overlay".into(),
        ));
    }
    let payload_path = acquired.path;
    if patch.source_kind == crate::models::PatchSourceKind::KaguraGames {
        if let Some(size) = patch.size_bytes {
            if fs::metadata(&payload_path)?.len() != size {
                return Err(PatchVaultError::InvalidInput("Kagura installer size changed. Review the release before installation.".into()));
            }
        }
    }

    // Compute payload SHA-256 (used both for manifest verification and future update detection).
    let payload_sha256 = if payload_path.is_file() {
        let actual = sha256_file(&payload_path)?;
        if let Some(expected) = patch.sha256.as_deref().filter(|s| !s.trim().is_empty()) {
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(PatchVaultError::ChecksumMismatch {
                    file: payload_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string(),
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
        Some(actual)
    } else {
        None
    };

    if patch.install_rules.python_installer.is_some() && payload_sha256.is_none() {
        return Err(PatchVaultError::InvalidInput("Python setup requires a checksummed archive.".into()));
    }
    let automatic = patch.id.starts_with("auto-");
    let publisher_zip = patch.id.starts_with("shiravune-url-");
    let neko = patch.id.starts_with("nekonyan-");
    if automatic || publisher_zip || neko {
        if automatic && patch.sha256.is_none() {
            return Err(PatchVaultError::InvalidInput(
                "Missing discovery checksum".into(),
            ));
        }
        if publisher_zip
            || payload_path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            validate_discovered_zip(&payload_path)?;
        } else if !crate::formats::archive(&payload_path.to_string_lossy()) {
            return Err(PatchVaultError::Archive(
                "Unsupported automatic download".into(),
            ));
        }
    }
    let extract_dir = stage_root.join("extracted");
    fs::create_dir_all(&extract_dir)?;
    if verify_only {
        validate_zip(&payload_path, false)?;
        extract_zip(&payload_path, &extract_dir)?;
    } else {
        unpack_payload(&payload_path, &extract_dir)?;
    }
    if automatic || publisher_zip || neko {
        let mut total = 0u64;
        let mut seen = BTreeSet::new();
        for item in WalkDir::new(&extract_dir).min_depth(1) {
            let item = item.map_err(|e| PatchVaultError::Archive(e.to_string()))?;
            let rel = item.path().strip_prefix(&extract_dir).unwrap();
            let name = normalize_rel_string(rel).to_lowercase();
            total = total.saturating_add(fs::symlink_metadata(item.path())?.len());
            if total > 2_000_000_000
                || seen.len() >= 20000
                || !seen.insert(name.clone())
                || name.split('/').any(|s| s.starts_with('.'))
                || (item.file_type().is_file() && !data_file(&name))
            {
                return Err(PatchVaultError::Archive(
                    "Archive needs manual review".into(),
                ));
            }
        }
    }
    let fakku = crate::fakku::prepare(game, &extract_dir, stage_root, patch.id.starts_with("fakku-"))?;
    let extract_dir = if fakku { stage_root.join("overlay") } else { extract_dir };
    let python = patch.install_rules.python_installer.is_some();
    let installer = if python {
        None
    } else {
        crate::formats::prepare(&extract_dir, &patch.id)?
    };
    if installer.is_some()
        && (patch.install_rules.archive_subpath.is_some()
            || patch.install_rules.strip_components.is_some()
            || patch.install_rules.target_subdir.is_some()
            || !patch.install_rules.delete_files.is_empty())
    {
        return Err(PatchVaultError::InvalidInput(
            "Installer packages cannot apply overlay rules".into(),
        ));
    }

    // Locate effective source root inside extracted payload.
    let mut source_root = extract_dir.clone();
    if let Some(sub) = &patch.install_rules.archive_subpath {
        let candidate = safe_join(&source_root, Path::new(sub))?;
        if !candidate.exists() {
            return Err(PatchVaultError::Archive(format!(
                "archive_subpath '{sub}' not found inside patch archive"
            )));
        }
        source_root = candidate;
    } else if let Some(strip) = patch.install_rules.strip_components {
        for _ in 0..strip {
            if let Some(only) = single_child_dir(&source_root)? {
                source_root = only;
            }
        }
    } else {
        // Smart auto-strip: peel up to 2 single top-level wrapper folders
        // (e.g. "BaldrSky_18+_Patch_v1.2/" or "Game_EN_FanTL_v2/Release/")
        // UNLESS it looks like an actual game root subdirectory (e.g. "www/", "game/",
        // "data/", "BepInEx/", or a Unity "*_Data/" folder).
        for _ in 0..2 {
            let Some(only) = single_child_dir(&source_root)? else {
                break;
            };
            let fname = only.file_name().unwrap_or_default();
            let name = fname.to_string_lossy().to_ascii_lowercase();
            let exists_in_game = game_dir.join(fname).exists();
            let is_preserved =
                PRESERVED_GAME_DIRS.contains(&name.as_str()) || name.ends_with("_data");
            if is_preserved || exists_in_game {
                break;
            }
            source_root = only;
        }
    }

    if python {
        source_root = crate::python_setup::prepare(game, patch, &source_root, stage_root)?;
    } else if ["apply_patch.py", "install.py"].iter().any(|s| source_root.join(s).is_file()) {
        return Err(PatchVaultError::InvalidInput("Use a verified Python installer release instead of copying this script.".into()));
    }

    if neko && source_root.join("adult.dat").is_file() {
        let entries = fs::read_dir(&source_root)?.collect::<std::io::Result<Vec<_>>>()?;
        if entries.iter().any(|e| {
            !e.path().is_file()
                || (e.file_name() != "adult.dat"
                    && !e
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt")))
        }) {
            return Err(PatchVaultError::Archive(
                "Unrecognized publisher layout".into(),
            ));
        }
        let overlay = stage_root.join("unity");
        let dest = overlay.join(crate::nekonyan::data_folder(game_dir)?);
        fs::create_dir_all(&dest)?;
        fs::rename(source_root.join("adult.dat"), dest.join("adult.dat"))?;
        source_root = overlay;
    }
    let target_root = match &patch.install_rules.target_subdir {
        Some(sub) if !sub.trim().is_empty() => safe_join(game_dir, Path::new(sub))?,
        _ => game_dir.to_path_buf(),
    };

    let prior = game
        .installed_patches
        .iter()
        .find(|i| i.receipt.patch_id == patch.id);
    let staged = installer.is_some();
    let save =
        |detected, tracked_files, dll_overrides, launch_options_hint| -> Result<InstallReceipt> {
            let receipt = InstallReceipt {
                detected,
                installer,
                patch_id: patch.id.clone(),
                patch_name: patch.patch_name.clone(),
                version: acquired
                    .resolved_version
                    .unwrap_or_else(|| patch.version.clone()),
                steam_appid: game.appid,
                steam_buildid: game.buildid.clone(),
                source_kind: patch.source_kind.clone(),
                installed_at: Utc::now(),
                files: tracked_files,
                dll_overrides,
                launch_options_hint,
                download: Some(
                    acquired
                        .resolved_download
                        .unwrap_or_else(|| patch.download.clone()),
                ),
                install_rules: patch.install_rules.clone(),
                payload_sha256,
                http_etag: acquired.http_etag,
                http_last_modified: acquired.http_last_modified,
                http_content_length: acquired.http_content_length,
            };

            let rdir = receipts_dir(game_dir);
            fs::create_dir_all(&rdir)?;
            let rpath = rdir.join(format!("{}.json", sanitize_id(&patch.id)));
            crate::config::write_atomic(&rpath, &serde_json::to_vec_pretty(&receipt)?, false)?;

            Ok(receipt)
        };
    // Compare selected packages even when the server has no range-readable index.
    if prior.is_none()
        && !staged
        && target_root == game_dir
        && patch.install_rules.delete_files.is_empty()
        && !game_dir.join(".patchvault").is_symlink()
        && !receipts_dir(game_dir).is_symlink()
        && !receipts_dir(game_dir)
            .join(format!("{}.json", sanitize_id(&patch.id)))
            .exists()
    {
        if let Some(files) = crate::detection::overlay_match(game_dir, &source_root, game, None)? {
            return save(
                true,
                files,
                patch.install_rules.dll_overrides.clone(),
                patch.install_rules.launch_options_hint.clone(),
            );
        }
    }
    let detected = prior.filter(|i| i.receipt.detected);
    if let Some(old) = detected.filter(|i| newer_overlay(&i.receipt, patch)) {
        let dir = receipts_dir(game_dir);
        let path = dir.join(format!("{}.json", sanitize_id(&patch.id)));
        if !staged
            && target_root == game_dir
            && patch.install_rules.delete_files.is_empty()
            && !game_dir.join(".patchvault").is_symlink()
            && !dir.is_symlink()
            && !path.is_symlink()
            && !path.with_extension("tmp").is_symlink()
        {
            if let Some(files) =
                crate::detection::overlay_match(game_dir, &source_root, game, Some(&old.receipt))?
            {
                let current: InstallReceipt = serde_json::from_slice(&fs::read(path)?)?;
                if current.detected
                    && current.version == old.receipt.version
                    && current.patch_id == patch.id
                {
                    return save(
                        true,
                        files,
                        patch.install_rules.dll_overrides.clone(),
                        patch.install_rules.launch_options_hint.clone(),
                    );
                }
            }
        }
    }
    if verify_only {
        return Err(PatchVaultError::InvalidInput(
            "Release does not match installed files".into(),
        ));
    }
    if prior.is_some_and(|i| !i.receipt.detected && i.receipt.installer.is_some() != staged) {
        return Err(PatchVaultError::InvalidInput(
            "Patch changed between installer and overlay. Review the new release.".into(),
        ));
    }
    if let Some(old) = detected {
        if !patch.install_rules.delete_files.is_empty()
            || target_root != game_dir
            || old.receipt.files.iter().any(|f| {
                let path = game_dir.join(&f.relative_path);
                path.is_symlink()
                    || (!staged && !source_root.join(&f.relative_path).is_file())
                    || sha256_file(&path).ok().as_ref() != f.installed_sha256.as_ref()
            })
        {
            return Err(PatchVaultError::InvalidInput(
                "Local files or patch layout changed. Review before updating.".into(),
            ));
        }
    }
    let github_zip = patch.tags.iter().any(|t| t == "github-zip");
    let reject_collisions = fakku || automatic || publisher_zip || neko || detected.is_some() || staged;
    if github_zip || reject_collisions {
        for entry in WalkDir::new(&source_root) {
            let entry = entry.map_err(|e| PatchVaultError::Archive(e.to_string()))?;
            let rel = entry.path().strip_prefix(&source_root).unwrap();
            let target = safe_join(&target_root, rel)?;
            if target.is_symlink()
                || (reject_collisions
                    && entry.file_type().is_file()
                    && target.exists()
                    && !game.installed_patches.iter().any(|i| {
                        i.receipt.patch_id == patch.id
                            && i.receipt
                                .files
                                .iter()
                                .any(|f| Path::new(&f.relative_path) == rel)
                    }))
            {
                return Err(PatchVaultError::InvalidInput(format!(
                    "{} already exists. Review before replacing it.",
                    rel.display()
                )));
            }
        }
    }
    // Validate the replacement before removing a working install.
    if detected.is_none()
        && receipts_dir(game_dir)
            .join(format!("{}.json", sanitize_id(&patch.id)))
            .exists()
    {
        uninstall_patch(game, &patch.id)?;
    }
    let backup_root = backups_dir(game_dir, &patch.id);
    fs::create_dir_all(&backup_root)?;

    let mut tracked_files: Vec<TrackedFile> = Vec::new();
    let mut detected_dlls: BTreeSet<String> =
        patch.install_rules.dll_overrides.iter().cloned().collect();

    // 1. Process explicit file deletions (back up first so uninstall restores them).
    for rel_del in &patch.install_rules.delete_files {
        let target = safe_join(game_dir, Path::new(rel_del))?;
        if target.is_file() {
            let orig_hash = sha256_file(&target)?;
            let rel_from_game = target
                .strip_prefix(game_dir)
                .map_err(|_| PatchVaultError::InvalidInput("Path outside game dir".into()))?;
            let backup_path = safe_join(&backup_root, rel_from_game)?;
            if let Some(parent) = backup_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&target, &backup_path)?;
            fs::remove_file(&target)?;
            tracked_files.push(TrackedFile {
                relative_path: normalize_rel_string(rel_from_game),
                overwritten: false,
                deleted: true,
                installed_sha256: None,
                original_sha256: Some(orig_hash),
            });
        }
    }

    // 2. Copy all files from source_root into target_root, backing up any existing files first.
    for entry in WalkDir::new(&source_root)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(&source_root)
            .map_err(|_| PatchVaultError::Archive("Failed to compute relative path".into()))?;
        let dest = safe_join(&target_root, rel)?;
        let rel_from_game = dest
            .strip_prefix(game_dir)
            .map_err(|_| PatchVaultError::InvalidInput("Target outside game directory".into()))?;

        // Detect proxy DLLs dropped into root (e.g. version.dll, winmm.dll, dinput8.dll, d3d11.dll).
        if rel_from_game.components().count() == 1 {
            if let Some(fname) = rel_from_game.file_name().and_then(|s| s.to_str()) {
                let lower = fname.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "version.dll"
                        | "winmm.dll"
                        | "dinput8.dll"
                        | "dsound.dll"
                        | "d3d9.dll"
                        | "d3d11.dll"
                        | "dxgi.dll"
                        | "winhttp.dll"
                        | "xinput1_3.dll"
                        | "xinput1_4.dll"
                        | "bink2w64.dll"
                        | "wsock32.dll"
                        | "dbghelp.dll"
                ) {
                    let stem = lower.trim_end_matches(".dll");
                    detected_dlls.insert(format!("{stem}=n,b"));
                }
            }
        }

        let mut overwritten = false;
        let mut original_sha256 = None;
        if dest.exists() {
            overwritten = true;
            original_sha256 = Some(sha256_file(&dest)?);
            let backup_dest = safe_join(&backup_root, rel_from_game)?;
            if let Some(parent) = backup_dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&dest, &backup_dest)?;
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(entry.path(), &dest)?;
        let installed_sha256 = Some(sha256_file(&dest)?);

        tracked_files.push(TrackedFile {
            relative_path: normalize_rel_string(rel_from_game),
            overwritten,
            deleted: false,
            installed_sha256,
            original_sha256,
        });
    }

    if tracked_files.is_empty() {
        return Err(PatchVaultError::Archive(
            "Patch archive did not contain any installable files".into(),
        ));
    }

    let dll_overrides: Vec<String> = detected_dlls.into_iter().collect();
    let launch_options_hint = patch.install_rules.launch_options_hint.clone().or_else(|| {
        if dll_overrides.is_empty() {
            None
        } else {
            Some(format!(
                r#"WINEDLLOVERRIDES="{}" %command%"#,
                dll_overrides.join(";")
            ))
        }
    });

    save(false, tracked_files, dll_overrides, launch_options_hint)
}

// Only discard PatchVault's own staged copies. Retain the source and update receipt.
pub fn delete_verified_installer(game: &SteamGame, id: &str) -> Result<bool> {
    let root = Path::new(&game.install_path).canonicalize()?;
    let statuses = crate::steam::inspect_game_receipts(&root, game.buildid.as_deref());
    let Some(item) = statuses.into_iter().find(|i| i.receipt.patch_id == id) else {
        return Ok(false);
    };
    let mut receipt = item.receipt;
    if !item.installer_verified || receipt.detected || receipt.steam_appid != game.appid
        || receipt.files.is_empty() || item.state != crate::models::PatchIntegrityState::Healthy
    {
        return Ok(false);
    }
    let Some(exe) = receipt.installer.as_deref() else { return Ok(false) };
    let folder = root.join("_patchvault_installers").join(sanitize_id(id));
    let standalone = exe == crate::formats::root_installer_name(id);
    let receipt_path = receipts_dir(&root).join(format!("{}.json", sanitize_id(id)));
    if id.is_empty() || receipt_path.canonicalize()? != receipt_path
        || !receipt.files.iter().any(|f| f.relative_path == exe)
    {
        return Ok(false);
    }
    let mut paths = Vec::new();
    for file in &receipt.files {
        let path = safe_join(&root, Path::new(&file.relative_path))?;
        if file.overwritten || file.deleted || path.canonicalize()? != path
            || (standalone && file.relative_path != exe)
            || (!standalone && !path.starts_with(&folder))
            || Some(sha256_file(&path)?) != file.installed_sha256
        {
            return Ok(false);
        }
        paths.push(path);
    }
    for path in paths {
        fs::remove_file(&path)?;
        prune_empty_parents(path.parent(), &root);
    }
    receipt.files.clear();
    crate::config::write_atomic(&receipt_path, &serde_json::to_vec_pretty(&receipt)?, false)?;
    Ok(true)
}

/// Remove added files and restore backups.
pub fn uninstall_patch(game: &SteamGame, patch_id: &str) -> Result<InstallReceipt> {
    let game_dir = PathBuf::from(&game.install_path);
    let rpath = receipts_dir(&game_dir).join(format!("{}.json", sanitize_id(patch_id)));
    if !rpath.exists() {
        return Err(PatchVaultError::NotFound(format!(
            "Patch '{patch_id}' is not installed for {}",
            game.name
        )));
    }
    let receipt: InstallReceipt = serde_json::from_str(&fs::read_to_string(&rpath)?)?;
    if receipt.detected {
        return Err(PatchVaultError::InvalidInput(
            "Detected outside PatchVault. No original files are available to restore.".into(),
        ));
    }
    let backup_root = backups_dir(&game_dir, patch_id);

    for tracked in &receipt.files {
        let target = safe_join(&game_dir, Path::new(&tracked.relative_path))?;
        let backup = safe_join(&backup_root, Path::new(&tracked.relative_path))?;
        if tracked.overwritten || tracked.deleted {
            if backup.exists() {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&backup, &target)?;
            }
        } else if target.exists() {
            let _ = fs::remove_file(&target);
            if tracked.relative_path != "patches/uncut.rpa" || !game_dir.join("game/patches.rpe").is_file() {
                prune_empty_parents(target.parent(), &game_dir);
            }
        }
    }

    let _ = fs::remove_file(&rpath);
    if backup_root.exists() {
        let _ = fs::remove_dir_all(&backup_root);
    }

    Ok(receipt)
}

fn acquire_payload(
    storage: &Storage,
    patch: &PatchEntry,
    stage_root: &Path,
) -> Result<AcquiredPayload> {
    match &patch.download {
        PatchDownload::LocalPath { path } => {
            let p = PathBuf::from(path);
            if !p.exists() {
                return Err(PatchVaultError::NotFound(format!(
                    "Local patch path not found: {path}"
                )));
            }
            Ok(AcquiredPayload {
                path: p,
                ..Default::default()
            })
        }
        PatchDownload::DirectUrl {
            url,
            filename,
            requires_account,
        } => {
            let fname = filename
                .clone()
                .or_else(|| filename_from_url(url))
                .unwrap_or_else(|| "patch.zip".into());
            let dest = stage_root.join(sanitize_filename(&fname));
            if requires_account.is_none() && patch.source_kind == crate::models::PatchSourceKind::KaguraGames
                && url.starts_with("https://kaguraserver.com/KaguraGames/EN/patch/") {
                if let Some(file) = patch.sha256.as_deref()
                    .and_then(|hash| crate::downloads::verified_copy(&fname, hash))
                {
                    fs::copy(file, &dest)?;
                    return Ok(AcquiredPayload { path: dest, ..Default::default() });
                }
            }
            let headers = download_with_auth(storage, url, requires_account.as_ref(), &dest)?;
            Ok(AcquiredPayload {
                path: dest,
                http_etag: headers.etag,
                http_last_modified: headers.last_modified,
                http_content_length: headers.content_length,
                ..Default::default()
            })
        }
        PatchDownload::GithubRelease {
            owner,
            repo,
            tag,
            asset_name,
            download_url,
        } => {
            let gh_token = storage
                .find_account(&AccountProvider::Github)?
                .and_then(|a| a.bearer_token);
            let (resolved_tag, fname, url) = match download_url {
                Some(u) if !u.is_empty() => (
                    tag.clone(),
                    asset_name
                        .clone()
                        .or_else(|| filename_from_url(u))
                        .unwrap_or_else(|| "release.zip".into()),
                    u.clone(),
                ),
                _ => {
                    let client = build_http_client()?;
                    let github = crate::github::Github { storage, client: &client, token: gh_token.as_deref() };
                    let (n, u, version) = resolve_github_release_asset(
                        &github, owner, repo, tag.as_deref(), asset_name.as_deref(),
                    )?;
                    (version.or_else(|| tag.clone()), n, u)
                }
            };
            let dest = stage_root.join(sanitize_filename(&fname));
            let headers = download_with_auth(storage, &url, Some(&AccountProvider::Github), &dest)?;
            Ok(AcquiredPayload {
                path: dest,
                http_etag: headers.etag,
                http_last_modified: headers.last_modified,
                http_content_length: headers.content_length,
                resolved_version: resolved_tag.clone(),
                resolved_download: Some(PatchDownload::GithubRelease {
                    owner: owner.clone(),
                    repo: repo.clone(),
                    tag: resolved_tag,
                    asset_name: Some(fname),
                    download_url: Some(url),
                }),
            })
        }
        PatchDownload::JastLink {
            game_id,
            game_link_id,
            label,
            ..
        } => {
            let signed_url = jast_generate_download_url(storage, *game_id, *game_link_id)?;
            let fname = filename_from_url(&signed_url)
                .or_else(|| label.clone())
                .unwrap_or_else(|| format!("jast_{game_id}_{game_link_id}.zip"));
            let dest = stage_root.join(sanitize_filename(&fname));
            let headers = download_with_auth(storage, &signed_url, None, &dest)?;
            Ok(AcquiredPayload {
                path: dest,
                http_etag: headers.etag,
                http_last_modified: headers.last_modified,
                http_content_length: headers.content_length,
                ..Default::default()
            })
        }
        PatchDownload::ExternalPortal {
            page_url,
            instructions,
            ..
        } => Err(PatchVaultError::InvalidInput(format!(
            "This patch requires manual download from {page_url}. {} After downloading, use Local Archive Import.",
            instructions.as_deref().unwrap_or("")
        ))),
    }
}

#[derive(Debug, Default)]
struct HttpMeta {
    etag: Option<String>,
    last_modified: Option<String>,
    content_length: Option<u64>,
}

fn extract_http_meta(headers: &reqwest::header::HeaderMap) -> HttpMeta {
    HttpMeta {
        etag: headers
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(String::from),
        last_modified: headers
            .get(LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(String::from),
        content_length: headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok()),
    }
}

pub(crate) fn attach_auth_headers(
    storage: &Storage,
    mut req: reqwest::blocking::RequestBuilder,
    url: &str,
    required_provider: Option<&AccountProvider>,
) -> Result<reqwest::blocking::RequestBuilder> {
    if url.starts_with("https://download.patch.moe/") {
        return Ok(req.header(reqwest::header::REFERER, crate::shiravune::HOME));
    }
    let matching = if url.starts_with("https://") {
        storage.find_account_for_url(url)?
    } else {
        None
    };
    let account = if let Some(prov) = required_provider {
        let acct = matching.filter(|a| &a.provider == prov);
        if acct.is_none() && prov != &AccountProvider::Github {
            return Err(PatchVaultError::Auth {
                provider: prov.as_str().into(),
                message: format!(
                    "Sign into your {} account in Accounts to download this patch",
                    prov.display_name()
                ),
            });
        }
        acct
    } else {
        matching
    };

    if let Some(acct) = account {
        if let Some(token) = acct.bearer_token {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(cookie) = acct.cookie_header {
            req = req.header(COOKIE, cookie);
        }
    }
    Ok(req)
}

fn browser_check(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get("cf-mitigated")
        .is_some_and(|v| v == "challenge")
}
fn html_page(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"))
}

fn download_with_auth(
    storage: &Storage,
    url: &str,
    required_provider: Option<&AccountProvider>,
    dest: &Path,
) -> Result<HttpMeta> {
    let client = build_http_client()?;
    let req = attach_auth_headers(
        storage,
        client
            .get(url)
            .timeout(std::time::Duration::from_secs(1800)),
        url,
        required_provider,
    )?;

    let mut resp = req.send()?;
    if url.starts_with("https://kaguraserver.com/KaguraGames/EN/patch/") && resp.url().as_str() != url {
        return Err(PatchVaultError::InvalidInput("Kagura redirected the installer. Review the publisher page.".into()));
    }
    if browser_check(resp.headers()) {
        return Err(PatchVaultError::InvalidInput("The publisher requires a browser check. Open the publisher site, download the patch, then use Import.".into()));
    }
    if resp.status().is_success() && html_page(resp.headers()) {
        return Err(PatchVaultError::InvalidInput(
            "This link opens a web page. Download the patch there and use Import.".into(),
        ));
    }
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED
        || resp.status() == reqwest::StatusCode::FORBIDDEN
    {
        return Err(PatchVaultError::Auth {
            provider: required_provider
                .map(|p| p.as_str().to_string())
                .unwrap_or_else(|| "storefront".into()),
            message: format!(
                "Access denied (HTTP {}). Check access on the publisher site.",
                resp.status()
            ),
        });
    }
    if !resp.status().is_success() {
        return Err(PatchVaultError::Archive(format!(
            "Download failed with HTTP {}",
            resp.status()
        )));
    }
    let meta = extract_http_meta(resp.headers());
    let mut out = fs::File::create(dest)?;
    io::copy(&mut resp, &mut out)?;
    Ok(meta)
}

/// Check whether an installed patch has a newer version across ALL source methods:
/// - Catalog feed / JAST account sync (matches by patch_id or JAST game_id + label)
/// - GitHub Release (live latest tag / asset URL check via GitHub API)
/// - Direct URL (authenticated HTTP HEAD checking ETag / Last-Modified / Content-Length)
/// - Local archive (live SHA-256 check on original source path)
pub fn check_patch_update(
    storage: &Storage,
    game: &SteamGame,
    receipt: &InstallReceipt,
    catalog_patches: &[PatchEntry],
) -> PatchUpdateInfo {
    let mut info = PatchUpdateInfo {
        appid: game.appid,
        game_name: game.name.clone(),
        patch_id: receipt.patch_id.clone(),
        patch_name: receipt.patch_name.clone(),
        source_kind: receipt.source_kind.clone(),
        installed_version: receipt.version.clone(),
        latest_version: receipt.version.clone(),
        update_available: false,
        reason: "Up to date".into(),
        updated_patch: None,
    };

    if receipt.source_kind == crate::models::PatchSourceKind::KaguraGames {
        if let Some(PatchDownload::DirectUrl { url, .. }) = &receipt.download {
            let title = crate::discovery::cached(storage, game).and_then(|d| d.kagura_title);
            if let Some(mut latest) = crate::kagura::newer(game.appid, title.as_deref().unwrap_or(&game.name), url) {
                latest.id = receipt.patch_id.clone();
                info.update_available = true;
                info.latest_version = latest.version.clone();
                info.reason = "A newer English installer is available from Kagura".into();
                info.updated_patch = Some(latest);
                return info;
            }
        }
    }
    if receipt.patch_id.starts_with("fakku-") {
        let Ok(latest) = crate::fakku::discover(game) else {
            info.reason = "Could not check the FAKKU release".into();
            return info;
        };
        if let (Some(PatchDownload::DirectUrl {url: old,..}), PatchDownload::DirectUrl {url,..}) = (&receipt.download,&latest.download) {
            if old != url {
                info.update_available = true;
                info.latest_version = "New release".into();
                info.reason = "FAKKU published a new download".into();
                info.updated_patch = Some(latest);
                return info;
            }
        }
    }
    if receipt.patch_id.starts_with("nekonyan-") {
        let release = crate::nekonyan::discover(storage, game, false)
            .ok()
            .and_then(|rows| rows.into_iter().find(|p| p.id == receipt.patch_id));
        let Some(patch) = release else {
            info.reason = "Could not verify the NekoNyan release".into();
            return info;
        };
        if let (
            Some(PatchDownload::DirectUrl { url: old, .. }),
            PatchDownload::DirectUrl { url, .. },
        ) = (&receipt.download, &patch.download)
        {
            if old != url {
                info.update_available = true;
                info.reason = "NekoNyan published a new download".into();
                info.latest_version = "New release".into();
                info.updated_patch = Some(patch);
                return info;
            }
        }
    }
    if receipt.patch_id.starts_with("shiravune-url-") {
        info.reason = "Could not verify the publisher release".into();
        if let Ok((mut latest, changed)) =
            crate::detection::publisher_update(storage, game, receipt)
        {
            if changed {
                latest.id = receipt.patch_id.clone();
                info.latest_version = latest.version.clone();
                info.update_available = true;
                info.reason = "Shiravune published a different ZIP".into();
                info.updated_patch = Some(latest);
            } else {
                info.reason = "Publisher ZIP unchanged".into();
            }
        }
        return info;
    }
    if receipt.patch_id.starts_with("auto-") {
        // Re-check both the title match and the published digest, never just an HTTP timestamp.
        info.reason = "Could not verify the current mirror".into();
        if let Ok(report) = crate::discovery::discover(storage, game, true) {
            if let Some(patch) = report
                .patches
                .into_iter()
                .find(|p| p.id == receipt.patch_id)
            {
                if patch.sha256 == receipt.payload_sha256 {
                    info.reason = "Mirror checksum unchanged".into();
                } else {
                    info.latest_version = patch.version.clone();
                    info.update_available = true;
                    info.reason = "Mirror published a new checksum".into();
                    info.updated_patch = Some(patch);
                }
            }
        }
        return info;
    }

    // 1. Check refreshed catalog first (covers CatalogFeed, GithubRepo in sources, JastUsa links).
    if let Some(cat_patch) = find_matching_catalog_patch(receipt, catalog_patches) {
        let version_differs = !cat_patch.version.is_empty()
            && cat_patch.version != "latest"
            && cat_patch.version != receipt.version;
        let sha_differs = match (&cat_patch.sha256, &receipt.payload_sha256) {
            (Some(new_sha), Some(old_sha)) if !new_sha.is_empty() => {
                !new_sha.eq_ignore_ascii_case(old_sha)
            }
            _ => false,
        };
        let jast_link_changed = match (&cat_patch.download, &receipt.download) {
            (
                PatchDownload::JastLink {
                    game_link_id: new_id,
                    ..
                },
                Some(PatchDownload::JastLink {
                    game_link_id: old_id,
                    ..
                }),
            ) => new_id != old_id,
            _ => false,
        };
        if version_differs || sha_differs || jast_link_changed {
            info.update_available = true;
            info.latest_version = if !cat_patch.version.is_empty() {
                cat_patch.version.clone()
            } else {
                "new".into()
            };
            info.reason = if version_differs {
                format!("New version {} available in catalog", info.latest_version)
            } else if jast_link_changed {
                "New JAST USA download revision available".into()
            } else {
                "Updated checksum detected in catalog".into()
            };
            let mut next_patch = cat_patch.clone();
            // Preserve the installed patch_id so update replaces the same tracked slot cleanly.
            next_patch.id = receipt.patch_id.clone();
            info.updated_patch = Some(next_patch);
            return info;
        }
    }

    // 2. Method-specific live check based on the receipt's stored `download` provenance.
    let Some(ref download) = receipt.download else {
        return info;
    };

    match download {
        PatchDownload::GithubRelease {
            owner,
            repo,
            download_url: old_url,
            ..
        } => {
            let gh_token = storage
                .find_account(&AccountProvider::Github)
                .ok()
                .flatten()
                .and_then(|a| a.bearer_token);
            info.latest_version.clear();
            info.reason = format!("Could not verify GitHub release for {owner}/{repo}. Try again later.");
            if let Ok(client) = build_http_client() {
                let github = crate::github::Github { storage, client: &client, token: gh_token.as_deref() };
                let src = GithubRepoSource {
                    owner: owner.clone(),
                    repo: repo.clone(),
                    steam_appid_override: Some(game.appid),
                    enabled: true,
                };
                if let Ok(Some(mut latest)) =
                    fetch_github_repo_patch(&github, &src, Some(""))
                {
                    if latest.tags.iter().any(|t| t == "custom-setup") {
                        info.reason = "Could not verify an installable GitHub release. Review the release page.".into();
                        return info;
                    }
                    info.latest_version = latest.version.clone();
                    info.reason = "Up to date".into();
                    let new_url = match &latest.download {
                        PatchDownload::GithubRelease { download_url, .. } => download_url.clone(),
                        _ => None,
                    };
                    let tag_changed = !latest.version.is_empty()
                        && latest.version != "latest"
                        && latest.version != receipt.version;
                    let asset_changed = match (&new_url, old_url) {
                        (Some(nu), Some(ou)) => nu != ou,
                        _ => false,
                    };
                    let digest_changed = latest.sha256.as_ref().zip(receipt.payload_sha256.as_ref())
                        .is_some_and(|(new, old)| !new.eq_ignore_ascii_case(old));
                    if tag_changed || asset_changed || digest_changed {
                        latest.id = receipt.patch_id.clone();
                        info.update_available = true;
                        info.latest_version = latest.version.clone();
                        info.reason =
                            format!("New GitHub release {} on {owner}/{repo}", latest.version);
                        info.updated_patch = Some(latest);
                    }
                }
            }
        }

        PatchDownload::DirectUrl {
            url,
            filename,
            requires_account,
        } => {
            info.reason = "Could not verify the current download".into();
            if let Ok(client) = build_http_client() {
                if let Ok(req) =
                    attach_auth_headers(storage, client.head(url), url, requires_account.as_ref())
                {
                    if let Ok(resp) = req.send() {
                        if resp.status().is_success() {
                            let meta = extract_http_meta(resp.headers());
                            if html_page(resp.headers())
                                || browser_check(resp.headers())
                                || resp.url().as_str().ends_with("/404.html")
                            {
                                return info;
                            }
                            if (meta.etag.is_some() && receipt.http_etag.is_some())
                                || (meta.last_modified.is_some()
                                    && receipt.http_last_modified.is_some())
                                || (meta.content_length.is_some()
                                    && receipt.http_content_length.is_some())
                            {
                                info.reason = "Up to date".into();
                            }
                            let etag_changed = match (&meta.etag, &receipt.http_etag) {
                                (Some(n), Some(o)) => n != o,
                                _ => false,
                            };
                            let lm_changed =
                                match (&meta.last_modified, &receipt.http_last_modified) {
                                    (Some(n), Some(o)) => n != o,
                                    _ => false,
                                };
                            let len_changed =
                                match (meta.content_length, receipt.http_content_length) {
                                    (Some(n), Some(o)) => n != o,
                                    _ => false,
                                };
                            if etag_changed || lm_changed || len_changed {
                                let new_ver = meta
                                    .last_modified
                                    .clone()
                                    .or_else(|| meta.etag.clone())
                                    .unwrap_or_else(|| "updated".into());
                                info.update_available = true;
                                info.latest_version = new_ver.clone();
                                info.reason =
                                    "Remote file updated (HTTP HEAD metadata changed)".into();
                                info.updated_patch = Some(PatchEntry {
                                    id: receipt.patch_id.clone(),
                                    steam_appid: Some(game.appid),
                                    game_title: game.name.clone(),
                                    patch_name: receipt.patch_name.clone(),
                                    version: new_ver,
                                    publisher: "Direct URL".into(),
                                    source_kind: receipt.source_kind.clone(),
                                    source_label: url.clone(),
                                    category: None,
                                    description: format!("Updated direct download from {url}"),
                                    homepage: Some(url.clone()),
                                    sha256: None,
                                    size_bytes: meta.content_length,
                                    tags: vec!["updated".into()],
                                    download: PatchDownload::DirectUrl {
                                        url: url.clone(),
                                        filename: filename.clone(),
                                        requires_account: requires_account.clone(),
                                    },
                                    install_rules: receipt.install_rules.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }

        PatchDownload::LocalPath { path } => {
            let p = Path::new(path);
            if p.is_file() {
                if let (Ok(current_sha), Some(old_sha)) = (sha256_file(p), &receipt.payload_sha256)
                {
                    if !current_sha.eq_ignore_ascii_case(old_sha) {
                        let short_sha = &current_sha[..current_sha.len().min(8)];
                        let new_ver = format!("local-{short_sha}");
                        info.update_available = true;
                        info.latest_version = new_ver.clone();
                        info.reason = format!("Local archive changed on disk ({path})");
                        info.updated_patch = Some(PatchEntry {
                            id: receipt.patch_id.clone(),
                            steam_appid: Some(game.appid),
                            game_title: game.name.clone(),
                            patch_name: receipt.patch_name.clone(),
                            version: new_ver,
                            publisher: "Local Import".into(),
                            source_kind: receipt.source_kind.clone(),
                            source_label: path.clone(),
                            category: None,
                            description: format!("Updated local archive from {path}"),
                            homepage: None,
                            sha256: Some(current_sha),
                            size_bytes: fs::metadata(p).ok().map(|m| m.len()),
                            tags: vec!["local".into(), "updated".into()],
                            download: PatchDownload::LocalPath { path: path.clone() },
                            install_rules: receipt.install_rules.clone(),
                        });
                    }
                }
            }
        }

        PatchDownload::JastLink { .. } | PatchDownload::ExternalPortal { .. } => {}
    }

    info
}

fn find_matching_catalog_patch<'a>(
    receipt: &InstallReceipt,
    catalog_patches: &'a [PatchEntry],
) -> Option<&'a PatchEntry> {
    // A subscribed catalog can predate the release installed through title discovery.
    // Use the repository recorded in the receipt for live GitHub updates.
    if receipt.source_kind == crate::models::PatchSourceKind::GithubRepo
        && matches!(receipt.download, Some(PatchDownload::GithubRelease { .. }))
    {
        return None;
    }
    if let Some(exact) = catalog_patches.iter().find(|p| p.id == receipt.patch_id) {
        return Some(exact);
    }
    // For JAST USA links, a newer version may receive a new gameLinkId for the same gameId + label.
    if let Some(PatchDownload::JastLink {
        game_id: old_gid,
        label: old_label,
        ..
    }) = &receipt.download
    {
        return catalog_patches.iter().find(|p| match &p.download {
            PatchDownload::JastLink { game_id, label, .. } => {
                game_id == old_gid && label == old_label
            }
            _ => false,
        });
    }
    None
}

/// Update an installed patch to its latest available version (restoring original backups first
/// inside `install_patch`, then applying the new version cleanly).
pub fn update_installed_patch(
    storage: &Storage,
    game: &SteamGame,
    patch_id: &str,
    catalog_patches: &[PatchEntry],
) -> Result<InstallReceipt> {
    let installed = game
        .installed_patches
        .iter()
        .find(|p| p.receipt.patch_id == patch_id)
        .ok_or_else(|| {
            PatchVaultError::NotFound(format!(
                "Patch '{patch_id}' is not installed for {}",
                game.name
            ))
        })?;

    let check = check_patch_update(storage, game, &installed.receipt, catalog_patches);
    if let Some(updated_patch) = check.updated_patch {
        return install_patch(storage, game, &updated_patch);
    }

    if matches!(installed.receipt.download, Some(PatchDownload::GithubRelease { .. }))
        && check.latest_version.is_empty()
    {
        return Err(PatchVaultError::InvalidInput(check.reason));
    }
    if installed.receipt.detected {
        return Err(PatchVaultError::InvalidInput(
            "No confirmed update for this detected patch.".into(),
        ));
    }
    // Even if version metadata didn't change, allow forced re-apply from receipt provenance
    // (useful after Steam updates overwrite files).
    if let Some(cat_patch) = find_matching_catalog_patch(&installed.receipt, catalog_patches) {
        let mut p = cat_patch.clone();
        p.id = installed.receipt.patch_id.clone();
        return install_patch(storage, game, &p);
    }
    if let Some(ref download) = installed.receipt.download {
        let fallback = PatchEntry {
            id: installed.receipt.patch_id.clone(),
            steam_appid: Some(game.appid),
            game_title: game.name.clone(),
            patch_name: installed.receipt.patch_name.clone(),
            version: installed.receipt.version.clone(),
            publisher: "Re-apply".into(),
            source_kind: installed.receipt.source_kind.clone(),
            source_label: "Saved receipt".into(),
            category: None,
            description: "Re-applying patch from original source".into(),
            homepage: None,
            sha256: installed.receipt.payload_sha256.clone().filter(|_| installed.receipt.install_rules.python_installer.is_some()),
            size_bytes: None,
            tags: vec![],
            download: download.clone(),
            install_rules: installed.receipt.install_rules.clone(),
        };
        return install_patch(storage, game, &fallback);
    }

    Err(PatchVaultError::NotFound(format!(
        "No update source recorded for patch '{patch_id}'"
    )))
}

pub(crate) fn unpack_payload(payload: &Path, extract_dir: &Path) -> Result<()> {
    if payload.is_dir() {
        for entry in WalkDir::new(payload).into_iter().filter_map(|e| e.ok()) {
            let rel = entry
                .path()
                .strip_prefix(payload)
                .map_err(|_| PatchVaultError::Archive("Invalid local directory path".into()))?;
            if rel.as_os_str().is_empty() {
                continue;
            }
            let dest = safe_join(extract_dir, rel)?;
            if entry.file_type().is_dir() {
                fs::create_dir_all(&dest)?;
            } else if entry.file_type().is_file() {
                if let Some(p) = dest.parent() {
                    fs::create_dir_all(p)?;
                }
                fs::copy(entry.path(), &dest)?;
            }
        }
        return Ok(());
    }

    let name_lower = payload
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();

    if name_lower.ends_with(".zip") {
        extract_zip(payload, extract_dir)
    } else if name_lower.ends_with(".7z") {
        extract_7z(payload, extract_dir)
    } else if name_lower.ends_with(".tar.gz") || name_lower.ends_with(".tgz") {
        extract_tar_gz(payload, extract_dir)
    } else if name_lower.ends_with(".tar") {
        extract_tar(fs::File::open(payload)?, extract_dir)
    } else if [".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tar.zst", ".tzst"]
        .iter()
        .any(|ext| name_lower.ends_with(ext))
    {
        let mut child = crate::formats::seven_zip()?
            .args(["x", "-so", "--"])
            .arg(payload)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stream = child.stdout.take().unwrap();
        let result = extract_tar(&mut stream, extract_dir);
        if result.is_err() {
            let _ = child.kill();
        }
        let drain = io::copy(&mut stream, &mut io::sink());
        let status = child.wait()?;
        result?;
        drain?;
        if !status.success() {
            return Err(PatchVaultError::Archive("Invalid compressed TAR".into()));
        }
        Ok(())
    } else if name_lower.ends_with(".rar") {
        // Some distribution builds of 7-Zip omit the RAR codec.
        match std::process::Command::new("unrar")
            .args(["x", "-cfg-", "-p-", "-o-", "-idq", "--"])
            .arg(payload.canonicalize()?)
            .current_dir(extract_dir)
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) if output.status.success() => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                extract_via_7z_cli(payload, extract_dir)
            }
            _ => Err(PatchVaultError::Archive(
                "Unable to extract RAR. Check the archive and password protection.".into(),
            )),
        }
    } else if name_lower.ends_with(".cab") {
        extract_via_7z_cli(payload, extract_dir)
    } else if name_lower.ends_with(".exe") {
        if crate::formats::is_sfx(payload) {
            extract_via_7z_cli(payload, extract_dir)
        } else {
            fs::copy(payload, extract_dir.join(payload.file_name().unwrap()))?;
            Ok(())
        }
    } else {
        // Inspect magic bytes in case a URL had no extension.
        let mut magic = [0u8; 6];
        let mut f = fs::File::open(payload)?;
        let n = io::Read::read(&mut f, &mut magic)?;
        if n >= 4 && &magic[..4] == b"PK\x03\x04" {
            extract_zip(payload, extract_dir)
        } else if n >= 6 && &magic[..6] == b"7z\xbc\xaf\x27\x1c" {
            extract_7z(payload, extract_dir)
        } else if n >= 2 && &magic[..2] == b"\x1f\x8b" {
            extract_tar_gz(payload, extract_dir)
        } else {
            // Treat as a raw single drop-in file (e.g. patch.xp3, version.dll, adult.arc).
            let fname = payload
                .file_name()
                .ok_or_else(|| PatchVaultError::Archive("Missing filename".into()))?;
            fs::copy(payload, extract_dir.join(fname))?;
            Ok(())
        }
    }
}

fn data_file(name: &str) -> bool {
    matches!(
        name.rsplit_once('.').map(|(_, ext)| ext),
        Some(
            "alf"
                | "aai"
                | "pac"
                | "dat"
                | "xp3"
                | "arc"
                | "pck"
                | "bin"
                | "pak"
                | "rpa"
                | "txt"
                | "png"
                | "webp"
                | "ogg"
                | "json"
                | "csv"
        )
    )
}

fn validate_discovered_zip(path: &Path) -> Result<()> {
    validate_zip(path, true)
}

fn validate_zip(path: &Path, data_only: bool) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?)
        .map_err(|e| PatchVaultError::Archive(e.to_string()))?;
    let mut total = 0u64;
    let mut names = BTreeSet::new();
    for i in 0..zip.len() {
        let file = zip
            .by_index(i)
            .map_err(|e| PatchVaultError::Archive(e.to_string()))?;
        let name = file.name().to_lowercase();
        total = total.saturating_add(file.size());
        if total > 2_000_000_000
            || i >= 20000
            || file.enclosed_name().is_none()
            || name.contains([':', '\\'])
            || name.split('/').any(|s| s.starts_with('.'))
            || file.is_symlink()
            || !names.insert(name.clone())
        {
            return Err(PatchVaultError::Archive(
                "Archive needs manual review".into(),
            ));
        }
        if data_only && !file.is_dir() && !data_file(&name) {
            return Err(PatchVaultError::Archive(format!(
                "Review {} before manual installation",
                file.name()
            )));
        }
    }
    if total == 0 {
        return Err(PatchVaultError::Archive("Empty patch".into()));
    }
    Ok(())
}

fn extract_zip(archive_path: &Path, out_dir: &Path) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| PatchVaultError::Archive(format!("Invalid ZIP archive: {e}")))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| PatchVaultError::Archive(format!("ZIP entry error: {e}")))?;
        let rel = entry
            .enclosed_name()
            .filter(|_| !entry.is_symlink())
            .ok_or_else(|| PatchVaultError::Archive("Unsafe ZIP entry".into()))?;
        let dest = safe_join(out_dir, &rel)?;
        // Finder's AppleDouble sidecars can carry the same .exe suffix as setup.
        if rel.starts_with("__MACOSX") && (entry.is_dir()
            || rel.file_name().is_some_and(|n| n.to_string_lossy().starts_with("._")))
        {
            continue;
        }
        if entry.is_dir() {
            fs::create_dir_all(&dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = fs::File::create(&dest)?;
            io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

fn extract_7z(archive_path: &Path, out_dir: &Path) -> Result<()> {
    let mut total = 0u64;
    let mut seen = BTreeSet::new();
    sevenz_rust::decompress_file_with_extract_fn(archive_path, out_dir, |entry, reader, dest| {
        total = total.saturating_add(entry.size());
        let name = entry.name();
        if total > 8_000_000_000
            || seen.len() >= 50000
            || name.contains([':', '\\'])
            || !seen.insert(name.to_lowercase())
            || safe_join(out_dir, Path::new(name)).is_err()
        {
            return Err(sevenz_rust::Error::other("Unsafe or oversized 7z entry"));
        }
        sevenz_rust::default_entry_extract_fn(entry, reader, dest)
    })
    .map_err(|e| PatchVaultError::Archive(format!("7z extraction failed: {e}")))
}

fn extract_via_7z_cli(archive_path: &Path, out_dir: &Path) -> Result<()> {
    let output = crate::formats::seven_zip()?
        .args(["x", "-y", "-aos", "-snl-", "-snh-"])
        .arg(format!("-o{}", out_dir.display()))
        .arg("--")
        .arg(archive_path)
        .output()?;
    if !output.status.success() {
        return Err(PatchVaultError::Archive(format!(
            "7-Zip: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

fn extract_tar_gz(archive_path: &Path, out_dir: &Path) -> Result<()> {
    extract_tar(GzDecoder::new(fs::File::open(archive_path)?), out_dir)
}

fn extract_tar(reader: impl io::Read, out_dir: &Path) -> Result<()> {
    let mut tar = Archive::new(reader);
    let mut total = 0u64;
    for entry in tar.entries()? {
        let mut entry = entry?;
        total = total.saturating_add(entry.size());
        if total > 8_000_000_000
            || !(entry.header().entry_type().is_file() || entry.header().entry_type().is_dir())
        {
            return Err(PatchVaultError::Archive(
                "Unsafe or oversized TAR entry".into(),
            ));
        }
        let rel = entry.path()?.into_owned();
        let dest = safe_join(out_dir, &rel)?;
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&dest)?;
        } else if entry.header().entry_type().is_file() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = fs::File::create(&dest)?;
            io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

fn single_child_dir(dir: &Path) -> Result<Option<PathBuf>> {
    let mut dirs = Vec::new();
    let mut files = 0usize;
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "__MACOSX" || name_str == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        } else {
            files += 1;
        }
    }
    if files == 0 && dirs.len() == 1 {
        Ok(Some(dirs.remove(0)))
    } else {
        Ok(None)
    }
}

fn safe_join(base: &Path, rel: &Path) -> Result<PathBuf> {
    let mut out = base.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PatchVaultError::Archive(format!(
                    "Unsafe path component in archive/rules: {}",
                    rel.display()
                )));
            }
        }
    }
    Ok(out)
}

fn normalize_rel_string(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn prune_empty_parents(mut dir: Option<&Path>, stop_at: &Path) {
    while let Some(current) = dir {
        if current == stop_at || !current.starts_with(stop_at) {
            break;
        }
        let is_empty = fs::read_dir(current)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if !is_empty {
            break;
        }
        let _ = fs::remove_dir(current);
        dir = current.parent();
    }
}

fn filename_from_url(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw).ok()?;
    parsed
        .path_segments()?
        .next_back()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "payload.bin".into()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{InstallRules, PatchIntegrityState, PatchSourceKind};
    use crate::steam::inspect_game_receipts;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn publisher_challenges_are_not_account_failures() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("content-type", "text/html; charset=UTF-8".parse().unwrap());
        assert!(html_page(&headers));
        assert!(!browser_check(&headers));
        headers.insert("cf-mitigated", "challenge".parse().unwrap());
        assert!(browser_check(&headers));
    }

    #[test]
    fn detected_github_update_only_adopts_an_exact_overlay() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("game");
        fs::create_dir(&root).unwrap();
        let mut game: SteamGame = serde_json::from_value(serde_json::json!({
            "appid":42,"name":"Test","install_dir":"game","install_path":root,
            "library_path":tmp.path(),"size_on_disk":1
        }))
        .unwrap();
        let mut patch: PatchEntry = serde_json::from_value(serde_json::json!({
            "id":"example","steam_appid":42,"game_title":"Test","patch_name":"Example",
            "version":"v1.0.0","source_kind":"github_repo","tags":["github-zip"],
            "download":{"kind":"github_release","owner":"test","repo":"game",
            "download_url":"https://github.com/test/game/releases/download/latest/game.zip"}
        }))
        .unwrap();
        let run = |game: &SteamGame, patch: &mut PatchEntry, content: &[u8], verify| {
            let stage = TempDir::new().unwrap();
            let path = stage.path().join("patch.zip");
            let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            for name in ["script.rb", "second.dat"] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(content).unwrap();
            }
            zip.finish().unwrap();
            patch.sha256 = Some(sha256_file(&path).unwrap());
            install_patch_staged(
                AcquiredPayload {
                    path,
                    ..Default::default()
                },
                game,
                &root,
                patch,
                stage.path(),
                verify,
            )
        };
        let first = root.join("script.rb");
        let second = root.join("second.dat");
        fs::write(&first, b"old").unwrap();
        fs::write(&second, b"old").unwrap();
        assert!(run(&game, &mut patch, b"old", false).unwrap().detected);
        game.installed_patches = crate::steam::inspect_game_receipts(&root, None);
        patch.version = "v1.0.1".into();
        fs::write(&first, b"new").unwrap();
        assert!(run(&game, &mut patch, b"new", true).is_err());
        assert!(run(&game, &mut patch, b"new", false).is_err());
        assert_eq!(fs::read(&second).unwrap(), b"old");
        assert_eq!(
            crate::steam::inspect_game_receipts(&root, None)[0]
                .receipt
                .version,
            "v1.0.0"
        );
        fs::write(&second, b"new").unwrap();
        let receipt = run(&game, &mut patch, b"new", true).unwrap();
        assert!(receipt.detected);
        assert_eq!(receipt.version, "v1.0.1");
        assert!(crate::steam::inspect_game_receipts(&root, None)[0]
            .modified_files
            .is_empty());
    }

    #[test]
    fn install_verify_and_rollback_zip_patch() {
        let tmp = TempDir::new().unwrap();
        let storage = Storage::new(Some(tmp.path().join("data"))).unwrap();
        let game_dir = tmp.path().join("SteamGame");
        fs::create_dir_all(game_dir.join("data")).unwrap();
        fs::write(game_dir.join("data/script.bin"), b"censored-original").unwrap();

        // Build a zip with a single wrapper folder that should be auto-stripped.
        let zip_path = tmp.path().join("patch_v1.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("MyVN_18Plus_Patch/data/script.bin", opts)
                .unwrap();
            zw.write_all(b"uncensored-patched").unwrap();
            zw.start_file("MyVN_18Plus_Patch/adult_cg.arc", opts)
                .unwrap();
            zw.write_all(b"extra-cg-data").unwrap();
            zw.start_file("MyVN_18Plus_Patch/version.dll", opts)
                .unwrap();
            zw.write_all(b"proxy-dll").unwrap();
            zw.finish().unwrap();
        }

        let game = SteamGame {
            appid: 777777,
            name: "Sample VN".into(),
            install_dir: "SteamGame".into(),
            install_path: game_dir.to_string_lossy().to_string(),
            library_path: tmp.path().to_string_lossy().to_string(),
            buildid: Some("1001".into()),
            dlsite_id: None,
            size_on_disk: 1024,
            installed_patches: vec![],
            available_patches: vec![],
        };

        let patch = PatchEntry {
            id: "test-patch-1".into(),
            steam_appid: Some(777777),
            game_title: "Sample VN".into(),
            patch_name: "18+ Restoration".into(),
            version: "1.0.0".into(),
            publisher: "Custom".into(),
            source_kind: PatchSourceKind::LocalArchive,
            source_label: "Local".into(),
            category: None,
            description: "Test".into(),
            homepage: None,
            sha256: Some(sha256_file(&zip_path).unwrap()),
            size_bytes: None,
            tags: vec![],
            download: PatchDownload::LocalPath {
                path: zip_path.to_string_lossy().to_string(),
            },
            install_rules: InstallRules::default(),
        };

        // 1. Install
        let receipt = install_patch(&storage, &game, &patch).unwrap();
        assert_eq!(receipt.files.len(), 3);
        assert_eq!(receipt.dll_overrides, vec!["version=n,b"]);
        assert_eq!(
            fs::read(game_dir.join("data/script.bin")).unwrap(),
            b"uncensored-patched"
        );
        assert!(game_dir.join("adult_cg.arc").exists());

        // 2. Integrity check: healthy
        let statuses = inspect_game_receipts(&game_dir, Some("1001"));
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].state, PatchIntegrityState::Healthy);

        // 3. Simulate Steam update overwriting script.bin
        fs::write(game_dir.join("data/script.bin"), b"new-steam-update").unwrap();
        let statuses2 = inspect_game_receipts(&game_dir, Some("1002"));
        assert_eq!(statuses2[0].state, PatchIntegrityState::FilesModified);
        assert_eq!(statuses2[0].modified_files, vec!["data/script.bin"]);

        // 4. Uninstall cleanly restores original & deletes added files
        uninstall_patch(&game, "test-patch-1").unwrap();
        assert_eq!(
            fs::read(game_dir.join("data/script.bin")).unwrap(),
            b"censored-original"
        );
        assert!(!game_dir.join("adult_cg.arc").exists());
        assert!(!game_dir.join("version.dll").exists());
        assert!(inspect_game_receipts(&game_dir, Some("1001")).is_empty());
    }

    #[test]
    fn detects_and_applies_patch_update_preserving_original_backups() {
        let tmp = TempDir::new().unwrap();
        let storage = Storage::new(Some(tmp.path().join("data"))).unwrap();
        let game_dir = tmp.path().join("SteamGame");
        fs::create_dir_all(game_dir.join("data")).unwrap();
        fs::write(game_dir.join("data/script.bin"), b"original-steam-file").unwrap();

        let zip_path = tmp.path().join("patch.zip");
        // Write v1.0 archive
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("data/script.bin", opts).unwrap();
            zw.write_all(b"patched-v1").unwrap();
            zw.start_file("old_v1_only.txt", opts).unwrap();
            zw.write_all(b"v1-extra").unwrap();
            zw.finish().unwrap();
        }

        let mut game = SteamGame {
            appid: 888888,
            name: "Updateable VN".into(),
            install_dir: "SteamGame".into(),
            install_path: game_dir.to_string_lossy().to_string(),
            library_path: tmp.path().to_string_lossy().to_string(),
            buildid: Some("2001".into()),
            dlsite_id: None,
            size_on_disk: 1024,
            installed_patches: vec![],
            available_patches: vec![],
        };

        let patch_v1 = PatchEntry {
            id: "vn-patch".into(),
            steam_appid: Some(888888),
            game_title: "Updateable VN".into(),
            patch_name: "18+ Patch".into(),
            version: "1.0.0".into(),
            publisher: "Custom".into(),
            source_kind: PatchSourceKind::LocalArchive,
            source_label: "Local".into(),
            category: None,
            description: "v1".into(),
            homepage: None,
            sha256: None,
            size_bytes: None,
            tags: vec![],
            download: PatchDownload::LocalPath {
                path: zip_path.to_string_lossy().to_string(),
            },
            install_rules: InstallRules::default(),
        };

        install_patch(&storage, &game, &patch_v1).unwrap();
        game.installed_patches = inspect_game_receipts(&game_dir, Some("2001"));
        assert!(game_dir.join("old_v1_only.txt").exists());

        // Overwrite the local archive with v2.0 (removes old_v1_only.txt, adds new_v2_only.txt)
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("data/script.bin", opts).unwrap();
            zw.write_all(b"patched-v2").unwrap();
            zw.start_file("new_v2_only.txt", opts).unwrap();
            zw.write_all(b"v2-extra").unwrap();
            zw.finish().unwrap();
        }

        let check = check_patch_update(&storage, &game, &game.installed_patches[0].receipt, &[]);
        assert!(check.update_available);

        let updated_receipt = update_installed_patch(&storage, &game, "vn-patch", &[]).unwrap();
        assert_ne!(updated_receipt.version, "1.0.0");
        assert_eq!(
            fs::read(game_dir.join("data/script.bin")).unwrap(),
            b"patched-v2"
        );
        assert!(!game_dir.join("old_v1_only.txt").exists());
        assert!(game_dir.join("new_v2_only.txt").exists());

        // Uninstalling v2 must still restore the ORIGINAL Steam file, not v1!
        uninstall_patch(&game, "vn-patch").unwrap();
        assert_eq!(
            fs::read(game_dir.join("data/script.bin")).unwrap(),
            b"original-steam-file"
        );
        assert!(!game_dir.join("new_v2_only.txt").exists());
    }

    #[test]
    fn baldr_sky_and_english_fan_translation_full_lifecycle() {
        use crate::models::PatchCategory;

        let tmp = TempDir::new().unwrap();
        let storage = Storage::new(Some(tmp.path().join("data"))).unwrap();

        // 1. Baldr Sky (AppID 741140) Giga/NeXAS layout with wrapper folder + dinput8.dll proxy
        let baldr_dir = tmp.path().join("Baldr Sky");
        fs::create_dir_all(&baldr_dir).unwrap();
        fs::write(baldr_dir.join("BaldrSky.exe"), b"steam-baldr-exe").unwrap();
        fs::write(baldr_dir.join("Script.pac"), b"censored-steam-script-pac").unwrap();
        fs::write(baldr_dir.join("Voice.pac"), b"original-voice-pac").unwrap();

        let baldr_zip_v1 = tmp.path().join("baldr_sky_18plus_v1.zip");
        {
            let f = fs::File::create(&baldr_zip_v1).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("BaldrSky_18Plus_Restoration_v1.0/Script.pac", opts)
                .unwrap();
            zw.write_all(b"restored-18plus-script-v1").unwrap();
            zw.start_file("BaldrSky_18Plus_Restoration_v1.0/Update00.pac", opts)
                .unwrap();
            zw.write_all(b"restored-h-scenes-v1").unwrap();
            zw.start_file("BaldrSky_18Plus_Restoration_v1.0/dinput8.dll", opts)
                .unwrap();
            zw.write_all(b"proxy-hook-dll-v1").unwrap();
            zw.finish().unwrap();
        }

        let mut baldr_game = SteamGame {
            appid: 741140,
            name: "Baldr Sky".into(),
            install_dir: "Baldr Sky".into(),
            install_path: baldr_dir.to_string_lossy().to_string(),
            library_path: tmp.path().to_string_lossy().to_string(),
            buildid: Some("4452100".into()),
            dlsite_id: None,
            size_on_disk: 4096,
            installed_patches: vec![],
            available_patches: vec![],
        };

        let baldr_patch = PatchEntry {
            id: "baldr-sky-18plus-restoration".into(),
            steam_appid: Some(741140),
            game_title: "Baldr Sky".into(),
            patch_name: "Baldr Sky 18+ Restoration Patch".into(),
            version: "1.0.0".into(),
            publisher: "Community Restoration".into(),
            source_kind: PatchSourceKind::LocalArchive,
            source_label: "Local".into(),
            category: Some(PatchCategory::Adult18),
            description: "Restores cut 18+ scenes and Giga .pac updates".into(),
            homepage: None,
            sha256: None,
            size_bytes: None,
            tags: vec!["18+".into(), "restoration".into()],
            download: PatchDownload::LocalPath {
                path: baldr_zip_v1.to_string_lossy().to_string(),
            },
            install_rules: InstallRules::default(),
        };

        let r1 = install_patch(&storage, &baldr_game, &baldr_patch).unwrap();
        assert_eq!(r1.files.len(), 3);
        assert_eq!(r1.dll_overrides, vec!["dinput8=n,b"]);
        assert!(r1
            .launch_options_hint
            .as_deref()
            .unwrap()
            .contains("dinput8=n,b"));
        assert_eq!(
            fs::read(baldr_dir.join("Script.pac")).unwrap(),
            b"restored-18plus-script-v1"
        );
        assert!(baldr_dir.join("Update00.pac").exists());
        assert!(baldr_dir.join("dinput8.dll").exists());

        // Update Baldr Sky patch in-place to v1.1.0, then roll back to original Steam files.
        baldr_game.installed_patches = inspect_game_receipts(&baldr_dir, Some("4452100"));
        {
            let f = fs::File::create(&baldr_zip_v1).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("BaldrSky_18Plus_Restoration_v1.1/Script.pac", opts)
                .unwrap();
            zw.write_all(b"restored-18plus-script-v1.1").unwrap();
            zw.start_file("BaldrSky_18Plus_Restoration_v1.1/Update00.pac", opts)
                .unwrap();
            zw.write_all(b"restored-h-scenes-v1.1").unwrap();
            zw.start_file("BaldrSky_18Plus_Restoration_v1.1/dinput8.dll", opts)
                .unwrap();
            zw.write_all(b"proxy-hook-dll-v1.1").unwrap();
            zw.finish().unwrap();
        }
        let upd =
            update_installed_patch(&storage, &baldr_game, "baldr-sky-18plus-restoration", &[])
                .unwrap();
        assert_ne!(upd.version, "1.0.0");
        assert_eq!(
            fs::read(baldr_dir.join("Script.pac")).unwrap(),
            b"restored-18plus-script-v1.1"
        );
        uninstall_patch(&baldr_game, "baldr-sky-18plus-restoration").unwrap();
        assert_eq!(
            fs::read(baldr_dir.join("Script.pac")).unwrap(),
            b"censored-steam-script-pac"
        );
        assert!(!baldr_dir.join("Update00.pac").exists());
        assert!(!baldr_dir.join("dinput8.dll").exists());

        // 2. English Fan Translation patch (Unity *_Data/ + BepInEx/ + winhttp.dll)
        let jp_dir = tmp.path().join("JapaneseVN");
        fs::create_dir_all(jp_dir.join("JapaneseVN_Data")).unwrap();
        fs::write(
            jp_dir.join("JapaneseVN_Data/resources.assets"),
            b"jp-original-assets",
        )
        .unwrap();

        let tl_zip = tmp.path().join("en_fan_tl_v2.zip");
        {
            let f = fs::File::create(&tl_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file(
                "JapaneseVN_EN_FanTL_v2.0/JapaneseVN_Data/resources.assets",
                opts,
            )
            .unwrap();
            zw.write_all(b"en-translated-assets").unwrap();
            zw.start_file(
                "JapaneseVN_EN_FanTL_v2.0/BepInEx/plugins/EnglishTL.dll",
                opts,
            )
            .unwrap();
            zw.write_all(b"bepinex-tl-plugin").unwrap();
            zw.start_file("JapaneseVN_EN_FanTL_v2.0/winhttp.dll", opts)
                .unwrap();
            zw.write_all(b"doorstop-winhttp").unwrap();
            zw.finish().unwrap();
        }

        let jp_game = SteamGame {
            appid: 999123,
            name: "Japanese VN".into(),
            install_dir: "JapaneseVN".into(),
            install_path: jp_dir.to_string_lossy().to_string(),
            library_path: tmp.path().to_string_lossy().to_string(),
            buildid: Some("9001".into()),
            dlsite_id: None,
            size_on_disk: 2048,
            installed_patches: vec![],
            available_patches: vec![],
        };

        let tl_patch = PatchEntry {
            id: "jp-vn-en-fan-tl".into(),
            steam_appid: Some(999123),
            game_title: "Japanese VN".into(),
            patch_name: "English Fan Translation Patch".into(),
            version: "2.0.0".into(),
            publisher: "FanTL Team".into(),
            source_kind: PatchSourceKind::GithubRepo,
            source_label: "GitHub: fantl/jp-vn-english".into(),
            category: Some(PatchCategory::EnglishTranslation),
            description: "Full English fan translation using BepInEx + translated assets".into(),
            homepage: None,
            sha256: None,
            size_bytes: None,
            tags: vec!["english".into(), "fan-translation".into()],
            download: PatchDownload::LocalPath {
                path: tl_zip.to_string_lossy().to_string(),
            },
            install_rules: InstallRules::default(),
        };

        let r_tl = install_patch(&storage, &jp_game, &tl_patch).unwrap();
        assert_eq!(r_tl.dll_overrides, vec!["winhttp=n,b"]);
        assert_eq!(
            fs::read(jp_dir.join("JapaneseVN_Data/resources.assets")).unwrap(),
            b"en-translated-assets"
        );
        assert!(jp_dir.join("BepInEx/plugins/EnglishTL.dll").exists());
        assert!(jp_dir.join("winhttp.dll").exists());

        // Rollback restores Japanese assets cleanly and removes BepInEx + winhttp.dll
        uninstall_patch(&jp_game, "jp-vn-en-fan-tl").unwrap();
        assert_eq!(
            fs::read(jp_dir.join("JapaneseVN_Data/resources.assets")).unwrap(),
            b"jp-original-assets"
        );
        assert!(!jp_dir.join("BepInEx/plugins/EnglishTL.dll").exists());
        assert!(!jp_dir.join("winhttp.dll").exists());
    }
}

#[cfg(test)]
mod discovery_checks {
    use super::*;
    use std::io::Write;
    #[test]
    fn automatic_zip_rejects_scripts_traversal_metadata_and_executables() {
        for name in [
            "scripts/run.bat",
            "../save.dat",
            ".patchvault/receipts/evil.json",
            "patch/loader.dll",
            "setup.exe",
            "data.pac",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("test.zip");
            let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"test").unwrap();
            zip.finish().unwrap();
            assert_eq!(
                validate_discovered_zip(&path).is_ok(),
                name == "data.pac",
                "{name}"
            );
        }
    }
}

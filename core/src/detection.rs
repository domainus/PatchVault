//! Match existing overlays using the ZIP directory, without downloading the payload.
use crate::config::Storage;
use crate::error::{PatchVaultError, Result};
use crate::installer::{attach_auth_headers, PRESERVED_GAME_DIRS};
use crate::models::{InstallReceipt, PatchDownload, PatchEntry, SteamGame, TrackedFile};
use crate::steam::{receipts_dir, sanitize_id};
use reqwest::header::{CONTENT_RANGE, ETAG, LAST_MODIFIED, RANGE};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::Duration,
};

const LIMIT: u64 = 256 * 1024;
struct Entry {
    name: String,
    size: u64,
    crc: u32,
}
struct Index {
    entries: Vec<Entry>,
    size: u64,
    etag: Option<String>,
    modified: Option<String>,
}

// Only accept complete, single-disk central directories. Reject ZIP64 fields,
// ambiguous paths, symlinks and truncated/duplicate records rather than guessing.
fn directory(tail: &[u8], size: u64) -> Option<Vec<Entry>> {
    fn word(b: &[u8], p: usize) -> usize {
        u16::from_le_bytes([b[p], b[p + 1]]) as usize
    }
    fn long(b: &[u8], p: usize) -> u32 {
        u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
    }
    let pos = tail.windows(4).rposition(|b| b == b"PK\x05\x06")?;
    let end = tail.get(pos..)?;
    if end.len() < 22
        || end.len() != 22 + word(end, 20)
        || long(end, 4) != 0
        || word(end, 8) != word(end, 10)
    {
        return None;
    }
    let length = long(end, 12) as usize;
    let start = pos.checked_sub(length)?;
    if size.checked_sub((tail.len() - start) as u64)? != long(end, 16) as u64 {
        return None;
    }
    let mut rows = &tail[start..pos];
    let mut entries = vec![];
    let mut seen = HashSet::new();
    for _ in 0..word(end, 10) {
        let h = rows.get(..46)?;
        if &h[..4] != b"PK\x01\x02"
            || word(h, 8) & 1 != 0
            || long(h, 38) >> 28 == 10
            || long(h, 24) == u32::MAX
            || word(h, 34) != 0
        {
            return None;
        }
        let n = 46 + word(h, 28);
        let name = std::str::from_utf8(rows.get(46..n)?).ok()?;
        rows = rows.get(n + word(h, 30) + word(h, 32)..)?;
        if name.contains(['\\', ':', '\0'])
            || name
                .trim_end_matches('/')
                .split('/')
                .any(|p| p.starts_with('.') || p.is_empty())
            || !seen.insert(name.to_lowercase())
        {
            return None;
        }
        if !name.ends_with('/') {
            entries.push(Entry {
                name: name.to_owned(),
                size: long(h, 24) as u64,
                crc: long(h, 16),
            })
        }
    }
    (rows.is_empty() && !entries.is_empty()).then_some(entries)
}

fn local_index(path: &Path) -> Result<Option<Index>> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("overlay");
    fs::create_dir(&dir)?;
    crate::installer::unpack_payload(path, &dir)?;
    if crate::formats::prepare(&dir, "probe")?.is_some() {
        return Ok(None);
    }
    let mut entries = Vec::new();
    for item in walkdir::WalkDir::new(&dir) {
        let item = item.map_err(|e| PatchVaultError::Archive(e.to_string()))?;
        if !item.file_type().is_file() {
            continue;
        }
        let mut file = fs::File::open(item.path())?;
        let mut hash = crc32fast::Hasher::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        entries.push(Entry {
            name: item
                .path()
                .strip_prefix(&dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"),
            size: file.metadata()?.len(),
            crc: hash.finalize(),
        });
    }
    Ok(Some(Index {
        entries,
        size: fs::metadata(path)?.len(),
        etag: None,
        modified: None,
    }))
}

pub fn fingerprint(
    root: &Path,
    rules: &crate::models::InstallRules,
) -> Result<Option<Vec<TrackedFile>>> {
    if rules.installed_sha256.is_empty() {
        return Ok(None);
    }
    let mut files = vec![];
    let mut present = false;
    for (name, expected) in &rules.installed_sha256 {
        let mut path = root.to_path_buf();
        for part in name.split('/') {
            if part.is_empty() || part.starts_with('.') || part.contains([':', '\\']) {
                return Err(PatchVaultError::InvalidInput(
                    "Invalid fingerprint path".into(),
                ));
            }
            path.push(part);
            if path.is_symlink() {
                return Err(PatchVaultError::InvalidInput(
                    "Linked fingerprint path".into(),
                ));
            }
        }
        if !path.is_file() {
            continue;
        }
        present = true;
        let actual = crate::steam::sha256_file(&path)?;
        if actual.eq_ignore_ascii_case(expected) {
            files.push(TrackedFile {
                relative_path: name.clone(),
                installed_sha256: Some(actual),
                deleted: false,
                overwritten: false,
                original_sha256: None,
            });
        }
    }
    if !present {
        return Ok(None);
    }
    if files.len() != rules.installed_sha256.len() {
        return Err(PatchVaultError::InvalidInput(
            "Installed files differ from the catalog fingerprint".into(),
        ));
    }
    Ok(Some(files))
}

fn tail_range(size: u64) -> String {
    format!("bytes={}-{}", size - LIMIT, size - 1)
}

fn index(storage: &Storage, p: &PatchEntry) -> Result<Option<Index>> {
    let mut buf = Vec::new();
    let (size, etag, modified) = match &p.download {
        PatchDownload::LocalPath { path } if path.to_ascii_lowercase().ends_with(".zip") => {
            let mut f = fs::File::open(path)?;
            let size = f.metadata()?.len();
            f.seek(SeekFrom::Start(size.saturating_sub(LIMIT)))?;
            f.take(LIMIT).read_to_end(&mut buf)?;
            (size, None, None)
        }
        PatchDownload::LocalPath { path }
            if crate::formats::archive(path) || path.to_lowercase().ends_with(".exe") =>
        {
            return local_index(Path::new(path))
        }
        PatchDownload::DirectUrl {
            url,
            requires_account: None,
            ..
        }
        | PatchDownload::GithubRelease {
            download_url: Some(url),
            ..
        } if url.starts_with("https://")
            && url
                .split('?')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .ends_with(".zip") =>
        {
            let c = crate::publishers::build_http_client()?;
            let request = |range: Option<String>| -> Result<_> {
                let mut req = c.get(url).timeout(Duration::from_secs(6));
                if let Some(value) = range {
                    req = req.header(RANGE, value);
                }
                if url.starts_with("https://download.patch.moe/") {
                    req = attach_auth_headers(storage, req, url, None)?;
                }
                Ok(req
                    .send()
                    .and_then(|r| r.error_for_status())
                    .map_err(|e| e.without_url())?)
            };
            // GitHub's asset CDN rejects suffix ranges. With no published size,
            // use the response headers to locate the tail before reading the body.
            let github = matches!(p.download, PatchDownload::GithubRelease { .. })
                || url.starts_with("https://github.com/");
            let mut resp = request(if github {
                p.size_bytes.filter(|n| *n > LIMIT).map(tail_range)
            } else {
                Some(format!("bytes=-{LIMIT}"))
            })?;
            if resp.status().as_u16() == 200 {
                if let Some(n) = resp.content_length().filter(|n| *n > LIMIT) {
                    drop(resp);
                    resp = request(Some(tail_range(n)))?;
                }
            }
            let header = |key| {
                resp.headers()
                    .get(key)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let size = match resp.status().as_u16() {
                206 => header(CONTENT_RANGE).and_then(|s| s.split_once('/')?.1.parse::<u64>().ok()),
                200 => resp.content_length().filter(|n| *n <= LIMIT),
                _ => None,
            };
            let Some(size) = size else { return Ok(None) };
            let meta = (size, header(ETAG), header(LAST_MODIFIED));
            resp.take(LIMIT + 1).read_to_end(&mut buf)?;
            if buf.len() as u64 != size.min(LIMIT) {
                return Ok(None);
            }
            meta
        }
        _ => return Ok(None),
    };
    Ok(directory(&buf, size).map(|entries| Index {
        entries,
        size,
        etag,
        modified,
    }))
}

fn matches(
    root: &Path,
    entries: &mut [Entry],
    github_zip: bool,
) -> Result<Option<Vec<TrackedFile>>> {
    if entries.is_empty() {
        return Ok(None);
    }
    for _ in 0..2 {
        let Some((prefix, _)) = entries[0].name.split_once('/') else {
            break;
        };
        let lower = prefix.to_lowercase();
        if root.join(prefix).exists()
            || PRESERVED_GAME_DIRS.contains(&lower.as_str())
            || lower.ends_with("_data")
            || !entries
                .iter()
                .all(|e| e.name.split_once('/').is_some_and(|(p, _)| p == prefix))
        {
            break;
        }
        let count = prefix.len() + 1;
        for e in entries.iter_mut() {
            e.name.drain(..count);
        }
    }
    if !entries
        .iter()
        .any(|e| e.size > 0 && !e.name.to_lowercase().ends_with(".txt"))
    {
        return Ok(None);
    }
    let mut present = 0;
    let mut only_base_files = true;
    for e in entries.iter() {
        let mut path = root.to_path_buf();
        for part in e.name.split('/') {
            path.push(part);
            if path.is_symlink() {
                return Ok(None);
            }
        }
        if path.is_file() {
            present += 1;
            let name = e.name.to_ascii_lowercase();
            only_base_files &=
                name == "game.ini" || (name.starts_with("system/") && name.ends_with(".jpg"));
        }
    }
    // RPG Maker configuration and button graphics can already ship with the game.
    // Missing patch DLLs alongside just these originals are a fresh overlay.
    let fresh_overlay = github_zip
        && only_base_files
        && entries
            .iter()
            .any(|e| e.name.to_ascii_lowercase().ends_with(".dll"));
    if present == 0 || fresh_overlay {
        return Ok(None);
    }
    let conflict = || {
        PatchVaultError::InvalidInput(
            "Some patch files exist but do not match this release. Review before installing."
                .into(),
        )
    };
    if !github_zip && present != entries.len() {
        return Err(conflict());
    }
    let mut different = vec![];
    let mut files = vec![];
    for e in entries {
        let path = root.join(&e.name);
        if !path.is_file() || path.metadata()?.len() != e.size {
            different.push(e.name.clone());
            continue;
        }
        let mut f = fs::File::open(path)?;
        let mut sha = Sha256::new();
        let mut crc = crc32fast::Hasher::new();
        let mut buf = [0; 65536];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
            crc.update(&buf[..n]);
        }
        if crc.finalize() != e.crc {
            different.push(e.name.clone());
            continue;
        }
        files.push(TrackedFile {
            relative_path: e.name.clone(),
            overwritten: false,
            deleted: false,
            original_sha256: None,
            installed_sha256: Some(hex::encode(sha.finalize())),
        });
    }
    if !different.is_empty() {
        if github_zip
            && files.iter().any(|f| {
                !f.relative_path.eq_ignore_ascii_case("game.ini")
                    && !f.relative_path.to_lowercase().ends_with(".txt")
            })
        {
            return Err(PatchVaultError::PartialOverlay(different));
        }
        return Err(conflict());
    }
    Ok(Some(files))
}

pub fn detect(storage: &Storage, game: &SteamGame, p: &PatchEntry) -> Result<bool> {
    let r = &p.install_rules;
    if p.steam_appid != Some(game.appid) {
        return Ok(false);
    }
    let root = Path::new(&game.install_path);
    let (files, etag, modified, size) = if !r.installed_sha256.is_empty() {
        let Some(files) = fingerprint(root, r)? else {
            return Ok(false);
        };
        (files, None, None, p.size_bytes)
    } else {
        if r.archive_subpath.is_some()
            || r.target_subdir.is_some()
            || r.strip_components.is_some()
            || !r.delete_files.is_empty()
        {
            return Ok(false);
        }
        let Some(mut zip) = index(storage, p)? else {
            return Ok(false);
        };
        if p.id.starts_with("nekonyan-") {
            let mut data = zip
                .entries
                .iter()
                .filter(|e| !e.name.to_ascii_lowercase().ends_with(".txt"));
            if let (Some(file), None) = (data.next(), data.next()) {
                if file.name.rsplit('/').next() == Some("adult.dat")
                    && file.name.matches('/').count() <= 2
                {
                    let folder = crate::nekonyan::data_folder(root)?;
                    zip.entries = vec![Entry {
                        name: format!("{folder}/adult.dat"),
                        size: file.size,
                        crc: file.crc,
                    }];
                }
            }
        }
        let Some(files) = matches(
            root,
            &mut zip.entries,
            p.tags.iter().any(|t| t == "github-zip"),
        )?
        else {
            return Ok(false);
        };
        (files, zip.etag, zip.modified, Some(zip.size))
    };
    let receipt = InstallReceipt {
        installer: None,
        detected: true,
        patch_id: p.id.clone(),
        patch_name: p.patch_name.clone(),
        version: p.version.clone(),
        steam_appid: game.appid,
        steam_buildid: game.buildid.clone(),
        source_kind: p.source_kind.clone(),
        installed_at: chrono::Utc::now(),
        files,
        dll_overrides: r.dll_overrides.clone(),
        launch_options_hint: r.launch_options_hint.clone(),
        download: Some(p.download.clone()),
        install_rules: r.clone(),
        payload_sha256: match &p.download {
            PatchDownload::LocalPath { path } => Some(crate::steam::sha256_file(Path::new(path))?),
            _ => p.sha256.clone(),
        },
        http_etag: etag,
        http_last_modified: modified,
        http_content_length: size,
    };
    let dir = receipts_dir(root);
    if root.join(".patchvault").is_symlink() || dir.is_symlink() {
        return Ok(false);
    }
    fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("{}.json", sanitize_id(&p.id)));
    let bytes = serde_json::to_vec_pretty(&receipt)?;
    fs::File::create_new(dest)?.write_all(&bytes)?;
    Ok(true)
}

pub fn inspect(
    storage: &Storage,
    game: &SteamGame,
    report: &mut crate::discovery::Discovery,
) -> (bool, bool) {
    if !game.installed_patches.is_empty() {
        return (
            game.installed_patches.iter().any(|i| i.receipt.detected),
            false,
        );
    }
    let mut conflict = false;
    let started = std::time::Instant::now();
    let candidates = report.patches.iter().chain(game.available_patches.iter());
    // Local fingerprints are cheap and remain useful when a remote source is offline.
    let local = |p: &&PatchEntry| !p.install_rules.installed_sha256.is_empty();
    for p in candidates
        .clone()
        .filter(local)
        .chain(candidates.filter(|p| !local(p)))
    {
        if started.elapsed().as_secs() >= 12 {
            report.warnings.push(
                "Some installed files could not be checked in time. Refresh to retry.".into(),
            );
            break;
        }
        match detect(storage, game, p) {
            Ok(true) => return (true, false),
            Ok(false) => (),
            Err(e) => {
                if let PatchVaultError::PartialOverlay(files) = &e {
                    conflict = true;
                    if p.sha256.is_some()
                        && matches!(p.download, PatchDownload::GithubRelease { .. })
                    {
                        report.repairs.insert(p.id.clone(), files.clone());
                        continue;
                    }
                }
                conflict |= matches!(e, PatchVaultError::InvalidInput(_));
                report
                    .warnings
                    .push(format!("Checking installed files: {e}"));
            }
        }
    }
    (false, conflict)
}

// This CDN may redirect HEAD to an HTML error page. Use the same ranged
// request as discovery, comparing the whole ZIP length rather than the range.
pub fn publisher_update(
    storage: &Storage,
    game: &SteamGame,
    receipt: &InstallReceipt,
) -> Result<(PatchEntry, bool)> {
    let mut latest = crate::shiravune::resolve(game)?;
    let Some(zip) = index(storage, &latest)? else {
        return Err(PatchVaultError::Archive("Publisher ZIP unavailable".into()));
    };
    let (Some(PatchDownload::DirectUrl { url: old, .. }), PatchDownload::DirectUrl { url, .. }) =
        (&receipt.download, &latest.download)
    else {
        return Err(PatchVaultError::InvalidInput(
            "Missing publisher URL".into(),
        ));
    };
    let changed = old != url
        || receipt.http_content_length.is_some_and(|n| n != zip.size)
        || match (&receipt.http_etag, &zip.etag) {
            (Some(a), Some(b)) => a != b,
            _ => match (&receipt.http_last_modified, &zip.modified) {
                (Some(a), Some(b)) => a != b,
                _ => return Err(PatchVaultError::Archive("No revision metadata".into())),
            },
        };
    latest.version = zip.modified.or(zip.etag).unwrap_or_else(|| "new".into());
    Ok((latest, changed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::{check_patch_update, uninstall_patch, update_installed_patch};
    use crate::steam::inspect_game_receipts;

    #[test]
    fn github_overlay_distinguishes_stock_files_from_partial_installs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut entries = ["Game.ini", "patch.dll", "options.rb"].map(|name| Entry {
            name: name.into(),
            size: 1,
            crc: crc32fast::hash(b"x"),
        });
        fs::write(root.join("Game.ini"), b"stock").unwrap();
        assert!(matches(root, &mut entries, true).unwrap().is_none());
        assert!(matches(root, &mut entries, false).is_err());
        fs::write(root.join("patch.dll"), b"x").unwrap();
        assert!(matches!(matches(root, &mut entries, true),
            Err(PatchVaultError::PartialOverlay(names)) if names == ["Game.ini", "options.rb"]));
        fs::write(root.join("patch.dll"), b"z").unwrap();
        assert!(matches!(
            matches(root, &mut entries, true),
            Err(PatchVaultError::InvalidInput(_))
        ));
        fs::write(root.join("patch.dll"), b"x").unwrap();
        fs::write(root.join("Game.ini"), b"x").unwrap();
        fs::write(root.join("options.rb"), b"x").unwrap();
        assert_eq!(matches(root, &mut entries, true).unwrap().unwrap().len(), 3);
    }

    fn archive(path: &Path, content: &[u8]) {
        let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, bytes) in [
            ("wrap/data/script.dat", content),
            ("wrap/extra.pac", b"extra".as_slice()),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn detect_manual_update_and_restore_original_manual_install() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let storage = Storage::new(Some(root.join("cfg"))).unwrap();
        let path = root.join("patch.zip");
        archive(&path, b"v1");
        let mut game:SteamGame=serde_json::from_value(serde_json::json!({
            "name":"Test","appid":42,"install_path":root,"install_dir":"Test","library_path":root,"size_on_disk":1
        })).unwrap();
        let patch: PatchEntry = serde_json::from_value(serde_json::json!({
            "id":"example","steam_appid":42,"game_title":"Test","patch_name":"Patch","version":"1",
            "source_kind":"local_archive","download":{"kind":"local_path","path":path}
        }))
        .unwrap();
        assert!(!detect(&storage, &game, &patch).unwrap());
        fs::create_dir(root.join("data")).unwrap();
        let file = root.join("data/script.dat");
        fs::write(&file, b"v1").unwrap();
        assert!(detect(&storage, &game, &patch).is_err());
        fs::write(root.join("extra.pac"), b"wrong").unwrap();
        assert!(detect(&storage, &game, &patch).is_err());
        assert!(!receipts_dir(root).exists());
        fs::write(root.join("extra.pac"), b"extra").unwrap();
        assert!(detect(&storage, &game, &patch).unwrap());
        game.installed_patches = inspect_game_receipts(root, None);
        let old = &game.installed_patches[0].receipt;
        assert!(old.detected);
        assert!(uninstall_patch(&game, "example").is_err());
        assert!(!check_patch_update(&storage, &game, old, &[]).update_available);
        archive(&path, b"v2");
        assert!(check_patch_update(&storage, &game, old, &[]).update_available);
        fs::write(&file, b"my changes").unwrap();
        assert!(update_installed_patch(&storage, &game, "example", &[]).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"my changes");
        fs::write(&file, b"v1").unwrap();
        let updated = update_installed_patch(&storage, &game, "example", &[]).unwrap();
        assert!(!updated.detected);
        assert_eq!(fs::read(&file).unwrap(), b"v2");
        uninstall_patch(&game, "example").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"v1");
        assert_eq!(fs::read(root.join("extra.pac")).unwrap(), b"extra");
    }
}

pub fn overlay_match(
    root: &Path,
    source: &Path,
    game: &SteamGame,
    prior: Option<&InstallReceipt>,
) -> Result<Option<Vec<TrackedFile>>> {
    let mut files = Vec::new();
    for item in walkdir::WalkDir::new(source) {
        let item = item.map_err(|e| PatchVaultError::Archive(e.to_string()))?;
        if !item.file_type().is_file() {
            continue;
        }
        let rel = item.path().strip_prefix(source).unwrap();
        let mut dest = root.to_owned();
        for component in rel.components() {
            dest.push(component);
            if dest.is_symlink() {
                return Err(PatchVaultError::InvalidInput(
                    "Linked patch destination".into(),
                ));
            }
        }
        if !dest.is_file() || dest.metadata()?.len() != item.path().metadata()?.len() {
            return Ok(None);
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        if prior.is_some_and(|old| !old.files.iter().any(|f| f.relative_path == name)) {
            return Ok(None);
        }
        if game
            .installed_patches
            .iter()
            .filter(|p| !prior.is_some_and(|old| old.patch_id == p.receipt.patch_id))
            .any(|p| p.receipt.files.iter().any(|f| f.relative_path == name))
        {
            return Err(PatchVaultError::InvalidInput(format!(
                "{name} is already managed by another patch"
            )));
        }
        let hash = crate::steam::sha256_file(item.path())?;
        if crate::steam::sha256_file(&dest)? != hash {
            return Ok(None);
        }
        files.push(TrackedFile {
            relative_path: name,
            installed_sha256: Some(hash),
            deleted: false,
            overwritten: false,
            original_sha256: None,
        });
    }
    if prior.is_some_and(|old| old.files.len() != files.len()) {
        return Ok(None);
    }
    Ok((!files.is_empty()).then_some(files))
}

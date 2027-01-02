use crate::config::{write_atomic, Storage};
use crate::error::{PatchVaultError, Result};
use crate::models::{ArchiveOrgPatchFile, PatchCategory, PatchEntry, SteamGame, VndbPatchHint};
use crate::publishers::{
    build_http_client, encode_archive_path, lookup_vndb_for_game, resolve_patch_url,
    search_archive_org_patches,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{io::Read, time::Duration};

#[derive(Serialize, Deserialize)]
pub struct Discovery {
    appid: u32,
    title: String,
    checked_at: DateTime<Utc>,
    #[serde(default)]
    pub kagura_title: Option<String>,
    #[serde(default)]
    pub kagura: Option<crate::kagura::Release>,
    #[serde(default)]
    pub parent: Option<crate::store::Parent>,
    #[serde(default)]
    pub portals: Vec<crate::store::Portal>,
    #[serde(skip_deserializing, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub repairs: std::collections::BTreeMap<String, Vec<String>>,
    pub patches: Vec<PatchEntry>,
    review: Vec<ArchiveOrgPatchFile>,
    #[serde(default)]
    pub vndb_disabled: bool,
    pub vndb: Option<VndbPatchHint>,
    pub warnings: Vec<String>,
}

fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || *c == '+')
        .flat_map(char::to_lowercase)
        .collect()
}

// Require both names to begin with the entire game title and end with a known
// patch description. A sequel number or edition between them is significant.
fn descriptor(game: &str, name: &str) -> Option<(PatchCategory, String)> {
    let key = compact(game);
    if key.chars().count() < 4 {
        return None;
    }
    let full = compact(name);
    let tail = full.strip_prefix(&key)?;
    let tail = tail.strip_prefix("steam").unwrap_or(tail);
    for (label, category) in [
        ("adultpatch", PatchCategory::Adult18),
        ("18+patch", PatchCategory::Adult18),
        ("18+restorationpatch", PatchCategory::Adult18),
        ("uncensorpatch", PatchCategory::Adult18),
        ("restorationpatch", PatchCategory::Restoration),
        ("englishpatch", PatchCategory::EnglishTranslation),
        ("englishtranslation", PatchCategory::EnglishTranslation),
        ("englishtranslationpatch", PatchCategory::EnglishTranslation),
        ("englishfantranslation", PatchCategory::EnglishTranslation),
        ("uncensoredpatch", PatchCategory::Adult18),
        ("r18patch", PatchCategory::Adult18),
        ("appenddisc", PatchCategory::AppendDisk),
        (
            "englishfantranslationpatch",
            PatchCategory::EnglishTranslation,
        ),
        ("appenddisk", PatchCategory::AppendDisk),
    ] {
        if let Some(version) = tail.strip_prefix(label) {
            let digits = version.strip_prefix('v').unwrap_or(version);
            if digits.len() <= 8 && digits.bytes().all(|b| b.is_ascii_digit()) {
                return Some((category, digits.to_owned()));
            }
        }
    }
    None
}

fn checksum(text: &str, filename: &str) -> Option<String> {
    let mut hashes = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let (hash, name) = line.trim().split_once(char::is_whitespace)?;
            (name.trim_start().trim_start_matches('*') == filename
                && hash.len() == 64
                && hash.bytes().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
        });
    let first = hashes.next()?;
    hashes.all(|h| h == first).then_some(first)
}

fn fetch_hash(file: &ArchiveOrgPatchFile) -> Option<String> {
    let path = file.checksum_path.as_ref()?;
    let url = format!(
        "https://archive.org/download/{}/{}",
        encode_archive_path(&file.item_id),
        encode_archive_path(path)
    );
    let response = build_http_client()
        .ok()?
        .get(url)
        .timeout(Duration::from_secs(3))
        .send()
        .ok()?
        .error_for_status()
        .ok()?;
    let mut body = String::new();
    response.take(65537).read_to_string(&mut body).ok()?;
    if body.len() > 65536 {
        return None;
    }
    checksum(&body, &file.file_name)
}

fn candidate(
    appid: u32,
    game: &str,
    f: &ArchiveOrgPatchFile,
    hash: &impl Fn(&ArchiveOrgPatchFile) -> Option<String>,
) -> Option<PatchEntry> {
    let lower = f.file_name.to_ascii_lowercase();
    let suffix = crate::formats::ARCHIVES
        .iter()
        .find(|ext| lower.ends_with(**ext))?;
    let stem = &f.file_name[..f.file_name.len() - suffix.len()];
    if f.file_path != f.file_name || !matches!(f.size_bytes, Some(1..=1_500_000_000)) {
        return None;
    }
    let (category, version) = descriptor(game, stem)?;
    let (item_category, item_version) = descriptor(game, &f.item_title)?;
    if category != item_category
        || (!version.is_empty() && !item_version.is_empty() && version != item_version)
    {
        return None;
    }
    let digest = hash(f)?;
    let mut patch = resolve_patch_url(&f.download_url, Some(appid), Some(game)).ok()?;
    patch.id = format!("auto-{appid}-{}", patch.id);
    patch.category = Some(category);
    patch.patch_name = f.item_title.clone();
    patch.version = if version.is_empty() {
        "mirror".into()
    } else {
        version
    };
    patch.description = format!("{} · SHA-256 checked on install", f.file_name);
    patch.homepage = Some(format!(
        "https://archive.org/details/{}",
        encode_archive_path(&f.item_id)
    ));
    patch.sha256 = Some(digest);
    patch.tags.clear();
    patch.size_bytes = f.size_bytes;
    Some(patch)
}

fn rank(
    report: &mut Discovery,
    files: Vec<ArchiveOrgPatchFile>,
    hash: impl Fn(&ArchiveOrgPatchFile) -> Option<String>,
) {
    let mut matches = Vec::new();
    for file in files {
        if let Some(patch) = candidate(report.appid, &report.title, &file, &hash) {
            if !matches
                .iter()
                .any(|(p, _): &(PatchEntry, _)| p.sha256 == patch.sha256)
            {
                matches.push((patch, file));
            }
        } else {
            report.review.push(file);
        }
    }
    let mut conflicts = false;
    for (patch, file) in &matches {
        if matches
            .iter()
            .filter(|(p, _)| p.category == patch.category)
            .count()
            > 1
        {
            report.review.push(file.clone());
            conflicts = true;
        } else {
            report.patches.push(patch.clone());
        }
    }
    if conflicts {
        report
            .warnings
            .push("Different downloads claim the same patch type. Review their sources.".into());
    }
}

fn cache(storage: &Storage, appid: u32) -> std::path::PathBuf {
    storage
        .data_dir
        .join("cache")
        .join(format!("discovery-v6-{appid}.json"))
}

pub fn cached(storage: &Storage, game: &SteamGame) -> Option<Discovery> {
    let raw = std::fs::read(cache(storage, game.appid)).ok()?;
    let report: Discovery = serde_json::from_slice(&raw).ok()?;
    let ttl = if report.patches.is_empty() || !report.warnings.is_empty() {
        300
    } else {
        3600
    };
    (report.appid == game.appid
        && report.title == game.name
        && (0..ttl).contains(&(Utc::now() - report.checked_at).num_seconds()))
    .then_some(report)
}

pub fn discover(storage: &Storage, game: &SteamGame, refresh: bool) -> Result<Discovery> {
    let config = storage.load_config()?;
    let vndb_enabled = config.vndb_lookup_enabled;
    if !refresh {
        if let Some(mut report) =
            cached(storage, game).filter(|r| !vndb_enabled || !r.vndb_disabled)
        {
            if !vndb_enabled {
                report.vndb = None;
            }
            return Ok(report);
        }
    }
    let mut report = Discovery {
        appid: game.appid,
        title: game.name.clone(),
        checked_at: Utc::now(),
        kagura_title: None,
        kagura: None,
        parent: None,
        portals: vec![],
        repairs: Default::default(),
        patches: vec![],
        review: vec![],
        warnings: vec![],
        vndb_disabled: !vndb_enabled,
        vndb: None,
    };
    let shortcut = crate::unifideck::is_shortcut(game.appid);
    std::thread::scope(|scope| {
        let community = scope.spawn(|| crate::community::discover(storage, &config, game, refresh));
        let store = scope.spawn(|| {
            if shortcut {
                Ok(crate::store::Listing::default())
            } else {
                crate::store::lookup(game.appid)
            }
        });
        let neko = scope.spawn(|| {
            if shortcut {
                Ok(vec![])
            } else {
                crate::nekonyan::discover(storage, game, refresh)
            }
        });
        let vn = vndb_enabled.then(|| {
            scope.spawn(|| {
                if shortcut {
                    lookup_vndb_for_game(None, Some(&game.name))
                } else {
                    lookup_vndb_for_game(Some(game.appid), None)
                }
            })
        });
        match search_archive_org_patches(&game.name, 5) {
            Ok(result) if shortcut => report.review = result.patches,
            Ok(result) => {
                let started = std::time::Instant::now();
                rank(&mut report, result.patches, |f| {
                    if started.elapsed().as_secs() < 5 {
                        fetch_hash(f)
                    } else {
                        None
                    }
                });
            }
            Err(e) => report.warnings.push(format!("Archive.org: {e}")),
        }
        match neko.join() {
            Ok(Ok(patches)) => {
                report.patches.splice(0..0, patches);
            }
            _ => report.warnings.push("NekoNyan catalog unavailable".into()),
        }
        if let Some(task) = vn {
            match task.join() {
                Ok(Ok(hint)) => report.vndb = hint,
                _ => report.warnings.push("VNDB lookup unavailable".into()),
            }
        }
        let listing = match store.join() {
            Ok(Ok(l)) => l,
            _ => {
                report
                    .warnings
                    .push("Steam publisher lookup unavailable".into());
                crate::store::Listing::default()
            }
        };
        // The embedded index uses Steam AppIDs, even when the store is offline.
        let mut listing = listing;
        if listing.publishers.is_empty() && crate::kagura::indexed(game.appid).is_some() {
            listing.publishers.push("Kagura Games".into());
        }
        if listing.name.is_empty() {
            listing.name = game.name.clone();
        }
        report.parent = listing.fullgame.take().filter(|p| {
            p.appid.parse::<u32>().is_ok_and(|id| id != 0 && id != game.appid)
        });
        report.portals = listing.portals();
        if report.parent.is_none() && report.portals.iter().any(|p| p.publisher == "Kagura Games") {
            report.kagura = crate::kagura::discover(game.appid, &listing.name);
            report.kagura_title = Some(listing.name.clone());
        }
        // Prefer a publisher product page over a generic search when VNDB identifies one.
        if let Some(vn) = &report.vndb {
            for link in &mut report.portals {
                let Some(host) = url::Url::parse(&link.url).ok().and_then(|u| {
                    u.host_str()
                        .map(|h| h.trim_start_matches("www.").to_owned())
                }) else {
                    continue;
                };
                if !matches!(
                    host.as_str(),
                    "kaguragames.com" | "denpasoft.com" | "mangagamer.com" | "jastusa.com"
                ) {
                    continue;
                }
                let mut pages = vn
                    .adult_releases
                    .iter()
                    .filter(|r| r.is_patch && r.official)
                    .filter_map(|r| r.official_url.as_ref())
                    .filter(|u| {
                        url::Url::parse(u).is_ok_and(|p| {
                            p.scheme() == "https"
                                && p.host_str()
                                    .is_some_and(|h| h.trim_start_matches("www.") == host)
                                && p.path() != "/"
                                && !crate::formats::archive(p.path())
                                && !p.path().to_lowercase().ends_with(".exe")
                        })
                    });
                if let (Some(page), None) = (pages.next(), pages.next()) {
                    link.url = page.clone();
                }
            }
        }
        let vn_shiravune = report.vndb.as_ref().is_some_and(|v| {
            v.steam_appid == game.appid
                && v.adult_releases.iter().any(|r| {
                    r.is_patch
                        && r.official
                        && r.freeware
                        && r.has_ero
                        && r.languages.iter().any(|l| l == "en")
                        && r.producers.iter().any(|s| s == "Shiravune")
                })
        });
        if listing.shiravune() || vn_shiravune {
            match crate::shiravune::resolve(game) {
                Ok(p) => report.patches.insert(0, p),
                Err(_) if vn_shiravune => report.warnings.push(
                    "Could not verify a unique Shiravune archive. Review the publisher page."
                        .into(),
                ),
                _ => (),
            }
        }
        if game.appid == 5056390 {
            match crate::fakku::discover(game) {
                Ok(p) => report.patches.insert(0,p),
                Err(_) => report.warnings.push("Could not verify FAKKU's Windows patch link.".into()),
            }
        }
        if let Ok((links, releases, warnings)) = community.join() {
            report.patches.extend(releases);
            report.portals.extend(links);
            report.warnings.extend(warnings);
        }
        report.portals.retain(|link| {
            !report
                .patches
                .iter()
                .any(|p| p.homepage.as_deref() == Some(&link.url))
        });
    });
    // A VNDB listing is corroborating metadata, not proof of mirror authorship.
    if let Some(vn) = &report.vndb {
        for patch in report
            .patches
            .iter_mut()
            .filter(|p| p.id.starts_with("auto-"))
        {
            let mut releases = vn.adult_releases.iter().filter(|r| {
                r.is_patch
                    && descriptor(&game.name, &r.title)
                        .is_some_and(|(category, _)| Some(category) == patch.category)
            });
            if let (Some(release), None) = (releases.next(), releases.next()) {
                patch.description = format!(
                    "{} · VNDB lists {} ({})",
                    patch.description, release.title, release.id
                );
            }
        }
    }
    write_atomic(
        &cache(storage, game.appid),
        &serde_json::to_vec(&report)?,
        false,
    )?;
    Ok(report)
}

pub fn select(storage: &Storage, game: &SteamGame, id: &str) -> Result<PatchEntry> {
    cached(storage, game)
        .and_then(|d| {
            d.patches
                .into_iter()
                .find(|p| p.id == id && p.steam_appid == Some(game.appid))
        })
        .ok_or_else(|| {
            PatchVaultError::NotFound("Discovery expired. Reopen the patch menu.".into())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> ArchiveOrgPatchFile {
        let filename = format!("{}.zip", name.replace(' ', ""));
        ArchiveOrgPatchFile {
            item_id: "mirror".into(),
            item_title: name.into(),
            file_name: filename.clone(),
            file_path: filename.clone(),
            download_url: format!("https://archive.org/download/mirror/{filename}"),
            checksum_path: Some(format!("{filename}.sha256")),
            size_bytes: Some(512),
            category: PatchCategory::Restoration,
            install_order: 1,
            is_exe_installer: false,
            locale_hint: None,
        }
    }
    fn empty() -> Discovery {
        Discovery {
            appid: 42,
            title: "Blue Moon".into(),
            checked_at: Utc::now(),
            kagura_title: None,
            kagura: None,
            parent: None,
            portals: vec![],
            repairs: Default::default(),
            patches: vec![],
            review: vec![],
            warnings: vec![],
            vndb_disabled: false,
            vndb: None,
        }
    }
    #[test]
    fn matches_distinct_patch_types_and_preserves_title_boundaries() {
        for (s, kind) in [
            ("Blue Moon Adult Patch 101", PatchCategory::Adult18),
            ("Blue Moon English Patch", PatchCategory::EnglishTranslation),
            ("Blue Moon Append Disk 2", PatchCategory::AppendDisk),
            ("Blue Moon Append Disc 1", PatchCategory::AppendDisk),
            (
                "Blue Moon English Translation Patch",
                PatchCategory::EnglishTranslation,
            ),
            ("Blue Moon R18 Patch", PatchCategory::Adult18),
        ] {
            let p = candidate(42, "Blue Moon", &file(s), &|_| Some("a".repeat(64))).unwrap();
            assert_eq!(p.category, Some(kind));
            assert_eq!(p.steam_appid, Some(42));
        }
        for s in [
            "Blue Moon II Adult Patch",
            "Blue Moon 2 English Patch",
            "Blue Moon Remaster Adult Patch",
            "Blue Moon Full Game",
            "Blue Moon Adult Patch + Game",
            "Other Blue Moon English Patch",
        ] {
            assert!(descriptor("Blue Moon", s).is_none());
        }
        assert!(descriptor("夜空の星", "夜空の星 English Patch").is_some());
    }
    #[test]
    fn rejects_unrelated_or_conflicting_checksum_lines() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        assert_eq!(
            checksum(
                &format!("\u{feff}; SHA256\r\n{a} *Test File.zip\r\n"),
                "Test File.zip"
            ),
            Some(a.clone())
        );
        assert!(checksum(&format!("{a}  unrelated.zip"), "test.zip").is_none());
        assert!(checksum(&format!("{a} *test.zip\n{b} *test.zip"), "test.zip").is_none());
        assert!(checksum("abc *test.zip", "test.zip").is_none());
    }
    #[test]
    fn deduplicates_identical_mirrors_but_never_picks_between_conflicting_payloads() {
        let mut report = empty();
        let a = file("Blue Moon Adult Patch 101");
        let b = file("Blue Moon Adult Patch 102");
        rank(&mut report, vec![a.clone(), a.clone()], |_| {
            Some("a".repeat(64))
        });
        assert_eq!(report.patches.len(), 1);
        let mut report = empty();
        rank(&mut report, vec![a, b], |f| {
            Some(
                if f.item_title.ends_with('1') {
                    "a"
                } else {
                    "b"
                }
                .repeat(64),
            )
        });
        assert_eq!(report.review.len(), 2);
        assert!(report.patches.is_empty());
        assert!(!report.warnings.is_empty());
    }
    #[test]
    fn missing_digest_or_conflicting_metadata_requires_review() {
        let mut report = empty();
        let mut a = file("Blue Moon Adult Patch 101");
        rank(&mut report, vec![a.clone()], |_| None);
        a.item_title = "Blue Moon English Patch".into();
        rank(&mut report, vec![a], |_| Some("a".repeat(64)));
        assert_eq!(report.review.len(), 2);
        assert!(report.patches.is_empty());
    }
}

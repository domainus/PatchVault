//! Use the publisher's Steam product links, independent of title spelling and VNDB.
use crate::config::{write_atomic, Storage};
use crate::error::{PatchVaultError, Result};
use crate::models::{PatchCategory, PatchEntry, SteamGame};
use crate::publishers::{build_http_client, resolve_patch_url};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, time::Duration};

pub const HOME: &str = "https://patches.nekonyansoft.com/";

#[derive(Deserialize, Serialize)]
struct Release {
    name: String,
    download: String,
    steam: String,
}

fn parse(html: &str) -> Result<Vec<Release>> {
    let invalid = || PatchVaultError::Archive("Steam patch list unavailable".into());
    let data = html
        .split_once("window.__remixContext = ")
        .ok_or_else(invalid)?
        .1;
    let json = serde_json::Deserializer::from_str(data)
        .into_iter::<serde_json::Value>()
        .next()
        .ok_or_else(invalid)??;
    let groups = json["state"]["loaderData"]["routes/_index"]
        .as_array()
        .ok_or_else(invalid)?;
    let items = groups
        .iter()
        .find(|g| g["category"] == "Steam Patches")
        .and_then(|g| g["patches"].as_array())
        .ok_or_else(invalid)?;
    let entries: Vec<_> = items
        .iter()
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect();
    if entries.is_empty() {
        return Err(invalid());
    }
    Ok(entries)
}

fn catalog(storage: &Storage, refresh: bool) -> Result<Vec<Release>> {
    let path = storage.data_dir.join("cache/nekonyan.json");
    if !refresh
        && fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() < 21600)
    {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(rows) = serde_json::from_slice(&bytes) {
                return Ok(rows);
            }
        }
    }
    let mut body = String::new();
    build_http_client()?
        .get(HOME)
        .timeout(Duration::from_secs(6))
        .send()?
        .error_for_status()?
        .take(2_000_000)
        .read_to_string(&mut body)?;
    let rows = parse(&body)?;
    write_atomic(&path, &serde_json::to_vec(&rows)?, false)?;
    Ok(rows)
}

fn entry(row: &Release, appid: u32, title: &str) -> Option<PatchEntry> {
    let id = row
        .steam
        .strip_prefix("https://store.steampowered.com/app/")?
        .split('/')
        .next()?
        .parse::<u32>()
        .ok()?;
    let file = row
        .download
        .strip_prefix("https://cdn.nekonyansoft.com/patch/")?;
    if id != appid
        || file.split('/').any(|s| s.is_empty() || s.starts_with('.'))
        || file.contains(['?', '#', '%', '\\'])
        || !crate::formats::archive(file)
    {
        return None;
    }
    let mut patch = resolve_patch_url(&row.download, Some(appid), Some(title)).ok()?;
    patch.id = format!(
        "nekonyan-{appid}-{}",
        hex::encode(&sha2::Sha256::digest(row.name.as_bytes())[..8])
    );
    patch.patch_name = row.name.clone();
    patch.homepage = Some(HOME.into());
    patch.description = "Official Steam release".into();
    if row.name.contains("18+") {
        patch.category = Some(PatchCategory::Adult18);
    } else {
        patch.category = Some(PatchCategory::Mod);
        patch.tags.clear();
    }
    Some(patch)
}

use sha2::Digest;
pub fn discover(storage: &Storage, game: &SteamGame, refresh: bool) -> Result<Vec<PatchEntry>> {
    Ok(catalog(storage, refresh)?
        .iter()
        .filter_map(|row| entry(row, game.appid, &game.name))
        .collect())
}

// Some Unity patches ship a loose adult.dat plus instructions. Never guess between data folders.
pub fn data_folder(root: &Path) -> Result<String> {
    let mut dirs = fs::read_dir(root)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| {
            !name.starts_with('.') && !name.contains([':', '\\']) && name.ends_with("_Data")
        });
    match (dirs.next(), dirs.next()) {
        (Some(dir), None) => Ok(dir),
        _ => Err(PatchVaultError::InvalidInput(
            "Cannot identify a unique Unity data folder".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_steam_id_only_in_steam_section() {
        let html = r#"window.__remixContext = {"state":{"loaderData":{"routes/_index":[
        {"category":"Steam Patches","patches":[{"name":"Perfect Edition 18+ Steam Patch","steam":"https://store.steampowered.com/app/1044620/","download":"https://cdn.nekonyansoft.com/patch/test/a+b.zip"}]},
        {"category":"Updates","patches":[{"name":"Update","steam":"https://store.steampowered.com/app/1044620/","download":"https://cdn.nekonyansoft.com/patch/test/update.zip"}]}
        ]}}};</script>"#;
        let mut rows = parse(html).unwrap();
        assert_eq!(rows.len(), 1);
        let r = &mut rows[0];
        assert!(entry(r, 1044620, "Alternate title").is_some());
        assert!(entry(r, 104462, "Aokana").is_none());
        r.download = "https://cdn.nekonyansoft.com.example.org/patch/a.zip".into();
        assert!(entry(r, 1044620, "Aokana").is_none());
    }
}

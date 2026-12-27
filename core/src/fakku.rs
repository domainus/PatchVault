//! FAKKU's Electron installer wraps a data patch that Ren'Py loads directly.
use crate::error::{PatchVaultError, Result};
use crate::models::{PatchCategory, PatchEntry, SteamGame};
use crate::publishers::{build_http_client, resolve_patch_url};
use crate::{formats::seven_zip, steam::sha256_file};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read},
    path::Path,
    process::Stdio,
};

const HOME: &str = "https://deadofthebrain.com/";
fn invalid() -> PatchVaultError {
    PatchVaultError::Archive("Could not verify the publisher patch against this game.".into())
}

pub fn discover(game: &SteamGame) -> Result<PatchEntry> {
    if game.appid != 5056390 {
        return Err(invalid());
    }
    let response = build_http_client()?.get(HOME).send()?.error_for_status()?;
    if response.url().as_str() != HOME {
        return Err(invalid());
    }
    let html = response.text()?;
    let mut links = html
        .split("href=\"/Dead-of-the-Brain-Patcher-Windows-")
        .skip(1)
        .filter_map(|s| s.split_once("\"")?.0.strip_suffix("-Setup.exe.zip"))
        .filter(|v| v.split('.').all(|part| part.parse::<u32>().is_ok()));
    let version = links.next().ok_or_else(invalid)?;
    if links.next().is_some() {
        return Err(invalid());
    }
    let url = format!("{HOME}Dead-of-the-Brain-Patcher-Windows-{version}-Setup.exe.zip");
    let mut patch = resolve_patch_url(&url, Some(game.appid), Some(&game.name))?;
    patch.id = format!("fakku-{}", game.appid);
    patch.homepage = Some(HOME.into());
    patch.patch_name = "Dead of the Brain · Restore cut content".into();
    patch.description = "FAKKU Games · Install the publisher’s data patch directly.".into();
    patch.category = Some(PatchCategory::Restoration);
    Ok(patch)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    game_id: String,
    steam_app_id: u32,
    id: String,
    file: String,
}

// Select one member to stdout. Archive paths never become filesystem paths.
fn extract(archive: &Path, member: &str, dest: &Path, limit: u64) -> Result<()> {
    let mut child = seven_zip()?
        .args(["x", "-so", "--"])
        .arg(archive)
        .arg(member)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stream = child.stdout.take().unwrap().take(limit + 1);
    let result = fs::File::create_new(dest).and_then(|mut f| io::copy(&mut stream, &mut f));
    drop(stream);
    if !matches!(result,Ok(n) if n>0 && n<=limit) {
        let _ = child.kill();
    }
    if !child.wait()?.success() || !matches!(result,Ok(n) if n>0 && n<=limit) {
        return Err(invalid());
    }
    Ok(())
}

pub fn prepare(game: &SteamGame, root: &Path, stage: &Path, required: bool) -> Result<bool> {
    let exe = fs::read_dir(root)?.flatten().map(|e| e.path()).find(|p| {
        p.is_file()
            && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("FAKKU Games Patcher-Windows-") && n.ends_with("-Setup.exe")
            })
    });
    let Some(exe) = exe else {
        return if required { Err(invalid()) } else { Ok(false) };
    };
    let base = Path::new(&game.install_path);
    let identity: serde_json::Value =
        serde_json::from_slice(&fs::read(base.join("game/game-identity.json"))?)?;
    if identity["schemaVersion"] != 1 || !base.join("game/patches.rpe").is_file() {
        return Err(invalid());
    }
    let app = stage.join("app.7z");
    extract(&exe, "$PLUGINSDIR/app-64.7z", &app, 512 << 20)?;
    let meta = stage.join("manifest.json");
    extract(&app, "resources/patches/*.json", &meta, 65536)?;
    let m: Manifest = serde_json::from_slice(&fs::read(meta)?)?;
    if m.schema_version != 2
        || m.steam_app_id != game.appid
        || identity["id"] != m.game_id
        || m.id != "uncut"
        || !m
            .file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return Err(invalid());
    }
    let dir = stage.join("overlay/patches");
    fs::create_dir_all(&dir)?;
    let payload = dir.join("uncut.rpa");
    extract(
        &app,
        &format!("resources/patches/{}", m.file),
        &payload,
        2_000_000_000,
    )?;
    if m.file != format!("uncut-{}.rpa", &sha256_file(&payload)?[..12]) {
        return Err(invalid());
    }
    if base.join("patches").is_dir()
        && fs::read_dir(base.join("patches"))?.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.starts_with("uncut-") && n.ends_with(".rpa")
        })
    {
        return Err(PatchVaultError::InvalidInput(
            "An existing uncut patch is present. Review it before installing.".into(),
        ));
    }
    Ok(true)
}

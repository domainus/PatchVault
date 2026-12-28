//! Run a verified patch installer in the same NotProton prefix Steam created.
use crate::{
    error::{PatchVaultError, Result},
    models::SteamGame,
    steam::parse_vdf,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn runner(steam: &Path, appid: u32) -> Result<PathBuf> {
    let config = parse_vdf(&fs::read_to_string(steam.join("config/config.vdf"))?)?;
    let mapping = [
        "InstallConfigStore",
        "Software",
        "Valve",
        "Steam",
        "CompatToolMapping",
    ]
    .iter()
    .try_fold(&config, |node, key| node.get_ci(key));
    let name = mapping
        .and_then(|map| map.get_ci(&appid.to_string()).or_else(|| map.get_ci("0")))
        .and_then(|row| row.get_ci("name"))
        .and_then(|v| v.as_str())
        .filter(|s| {
            s.starts_with("notproton-")
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
        .ok_or_else(|| {
            PatchVaultError::InvalidInput(
                "Select NotProton in Steam's Compatibility settings and launch the game once."
                    .into(),
            )
        })?;
    let run = steam.join("compatibilitytools.d").join(name).join("run");
    if !run.is_file() {
        return Err(PatchVaultError::InvalidInput(
            "The selected NotProton runner is missing.".into(),
        ));
    }
    Ok(run)
}

pub fn installer(steam: &Path, game: &SteamGame, path: &Path) -> Result<Command> {
    let data = Path::new(&game.library_path)
        .join("steamapps/compatdata")
        .join(game.appid.to_string());
    if unsafe { libc::geteuid() } == 0
        || !data.join("notproton-build").is_file()
        || !data.join("pfx/drive_c").is_dir()
    {
        return Err(PatchVaultError::InvalidInput("Launch this game once with NotProton as your Steam user before installing a Windows patch.".into()));
    }
    let mut cmd = Command::new(runner(steam, game.appid)?);
    cmd.env("STEAM_COMPAT_DATA_PATH", data)
        .env("STEAM_COMPAT_APP_ID", game.appid.to_string())
        .env(
            "STEAM_COMPAT_CLIENT_INSTALL_PATH",
            steam.join("Steam.AppBundle/Steam/Contents/MacOS"),
        )
        .arg("runinprefix")
        .arg(path);
    Ok(cmd)
}

#[test]
fn uses_per_game_tool_and_rejects_traversal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("config")).unwrap();
    let tool = root.join("compatibilitytools.d/notproton-26/run");
    fs::create_dir_all(tool.parent().unwrap()).unwrap();
    fs::write(&tool, "").unwrap();
    let config = r#""InstallConfigStore" { "Software" { "Valve" { "Steam" { "CompatToolMapping" { "42" { "name" "notproton-26" } } } } } }"#;
    let path = root.join("config/config.vdf");
    fs::write(&path, config).unwrap();
    assert_eq!(runner(root, 42).unwrap(), tool);
    fs::write(
        path,
        config.replace("notproton-26", "notproton-26/../notproton-26"),
    )
    .unwrap();
    assert!(runner(root, 42).is_err());
}

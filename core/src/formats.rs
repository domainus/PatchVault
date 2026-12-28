use crate::error::{PatchVaultError, Result};
use crate::models::SteamGame;
use crate::steam::sha256_file;
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::{Command, Stdio},
};
use walkdir::WalkDir;

pub const DEMONS_103: &str = "ef78cac8e459f08943860097cb06f266f211798d36d550c8dd59fab5ee4cc379";
pub const YORU_105: &str = "08a816ec5d279d4336eb85f9cec89102a402b6745bc9c8e26d409036a236db82";

pub const ARCHIVES: &[&str] = &[
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".txz", ".tzst", ".tar", ".zip",
    ".7z", ".rar", ".cab",
];
pub fn archive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ARCHIVES.iter().any(|ext| name.ends_with(ext))
}

pub fn seven_zip() -> Result<Command> {
    let tools = ["7z", "7zz", "7za"];
    #[cfg(target_os = "macos")]
    let tools = tools
        .into_iter()
        .chain(["/opt/homebrew/bin/7zz", "/usr/local/bin/7zz"]);
    for name in tools {
        if Command::new(name)
            .arg("i")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            let mut cmd = Command::new(name);
            cmd.stdin(Stdio::null());
            return Ok(cmd);
        }
    }
    Err(PatchVaultError::Archive(
        "Install 7-Zip to read this format".into(),
    ))
}

pub fn is_sfx(path: &Path) -> bool {
    let Ok(mut command) = seven_zip() else {
        return false;
    };
    let Ok(list) = command.args(["l", "-slt", "--"]).arg(path).output() else {
        return false;
    };
    list.status.success()
        && matches!(
            String::from_utf8_lossy(&list.stdout)
                .lines()
                .find_map(|s| s.strip_prefix("Type = ")),
            Some("7z" | "zip" | "Rar" | "Rar5")
        )
}

fn check_pe(path: &Path) -> Result<()> {
    let mut f = fs::File::open(path)?;
    let mut header = [0; 64];
    f.read_exact(&mut header)?;
    let offset = u32::from_le_bytes(header[60..64].try_into().unwrap());
    f.seek(SeekFrom::Start(offset as u64))?;
    let mut sig = [0; 4];
    f.read_exact(&mut sig)?;
    if &header[..2] != b"MZ" || &sig != b"PE\0\0" {
        return Err(PatchVaultError::Archive(
            "Invalid Windows executable".into(),
        ));
    }
    Ok(())
}

pub(crate) fn root_installer_name(id: &str) -> String {
    format!("PatchVault-{}.exe", crate::steam::sanitize_id(id))
}

fn visual_patch(path: &Path) -> Result<bool> {
    has_marker(path, "Created with Visual Patch")
}

fn has_marker(path: &Path, label: &str) -> Result<bool> {
    let marker: Vec<_> = label.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut header = Vec::new();
    fs::File::open(path)?
        .take(2 * 1024 * 1024)
        .read_to_end(&mut header)?;
    Ok(header.windows(marker.len()).any(|bytes| bytes == marker))
}

// Keep setup.exe and its companion files together, outside the game's normal file layout.
pub fn prepare(root: &Path, id: &str) -> Result<Option<String>> {
    let mut installers = vec![];
    let mut contents = 0;
    for e in WalkDir::new(root).min_depth(1) {
        let e = e.map_err(|err| PatchVaultError::Archive(err.to_string()))?;
        let rel = e.path().strip_prefix(root).unwrap();
        let name = e.file_name().to_string_lossy().to_lowercase();
        if e.file_type().is_symlink()
            || name == ".patchvault"
            || name == "_patchvault_installers"
            || name.contains([':', '\\'])
        {
            return Err(PatchVaultError::Archive(
                "Unsafe or reserved archive entry".into(),
            ));
        }
        if !e.file_type().is_file() {
            continue;
        }
        contents += 1;
        if name.ends_with(".exe") {
            installers.push(rel.to_owned())
        }
    }
    if contents == 0 {
        return Err(PatchVaultError::Archive("Empty patch".into()));
    }
    if installers.is_empty() {
        return Ok(None);
    }
    if installers.len() > 1 {
        installers.retain(|p| {
            p.file_name().is_some_and(|n| {
                matches!(
                    n.to_string_lossy().to_lowercase().as_str(),
                    "setup.exe" | "install.exe"
                )
            })
        });
    }
    if installers.len() != 1 {
        return Err(PatchVaultError::Archive(
            "Multiple programs in this archive. Select the installer separately.".into(),
        ));
    }
    check_pe(&root.join(&installers[0]))?;
    // Visual Patch locates its target relative to the EXE itself.
    if contents == 1 && visual_patch(&root.join(&installers[0]))? {
        let name = root_installer_name(id);
        fs::rename(root.join(&installers[0]), root.join(&name))?;
        return Ok(Some(name));
    }
    let folder = Path::new("_patchvault_installers").join(crate::steam::sanitize_id(id));
    let temp = root.with_file_name("setup-files");
    fs::rename(root, &temp)?;
    fs::create_dir_all(root.join(&folder))?;
    for e in fs::read_dir(temp)? {
        let e = e?;
        fs::rename(e.path(), root.join(&folder).join(e.file_name()))?;
    }
    Ok(Some(
        folder
            .join(&installers[0])
            .to_string_lossy()
            .replace('\\', "/"),
    ))
}

// Older Protontricks needs a manifest name when Steam splits appinfo.vdf.
#[cfg(target_os = "linux")]
fn prefix_proton(root: &Path, appid: u32, games: &[SteamGame]) -> Option<String> {
    if root.join("appcache/appinfo.vdf").exists() || !root.join("appcache/appinfo").is_dir() {
        return None;
    }
    let mut prefixes = crate::steam::discover_library_folders(root)
        .ok()?
        .into_iter()
        .map(|lib| lib.join(format!("steamapps/compatdata/{appid}/config_info")))
        .filter_map(|p| p.canonicalize().ok());
    let file = prefixes.next()?;
    if prefixes.any(|p| p != file) {
        return None;
    }
    let config = fs::read_to_string(file).ok()?;
    let fonts = Path::new(config.lines().nth(1)?);
    if !fonts.ends_with("files/share/fonts") {
        return None;
    }
    let tool = fonts.ancestors().nth(3)?;
    let proton = games.iter().find(|g| {
        g.name.starts_with("Proton ")
            && Path::new(&g.install_path) == tool
            && tool.join("proton").is_file()
    })?;
    Some(proton.name.clone())
}

// Proton Experimental stalls before creating the wizard controls. Use a
// disposable Proton 9 prefix for this file-only patch, never downgrade the game.
#[cfg(target_os = "linux")]
fn run_yoru(steam: &Path, games: &[SteamGame], game: &SteamGame, exe: &Path) -> Result<()> {
    let tool = |name: &str, program: &str| {
        games
            .iter()
            .find(|g| g.name == name)
            .map(|g| Path::new(&g.install_path).join(program))
            .filter(|p| p.is_file())
            .ok_or_else(|| PatchVaultError::InvalidInput(format!("Install {name} in Steam first.")))
    };
    let runtime = tool("Steam Linux Runtime 3.0 (sniper)", "_v2-entry-point")?;
    let proton = tool("Proton 9.0", "proton")?;
    let prompt = std::path::PathBuf::from(std::env::var_os("PATCHVAULT_PROMPT").unwrap());
    let prefix = prompt.join("prefix");
    fs::create_dir(&prefix)?;
    let status = Command::new(runtime)
        .args(["--verb=run", "--"])
        .arg(proton)
        .arg("run")
        .arg(std::env::current_exe()?.with_file_name("installer.exe"))
        .arg(exe)
        .arg(&game.install_path)
        .arg(&prompt)
        .env("STEAM_COMPAT_CLIENT_INSTALL_PATH", steam)
        .env("STEAM_COMPAT_DATA_PATH", prefix)
        .env("STEAM_COMPAT_MOUNTS", &game.library_path)
        .env("PROTON_NO_FSYNC", "1")
        .current_dir(&prompt)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() || !prompt.join("accepted").exists() {
        return Err(PatchVaultError::InvalidInput(
            if prompt.join("declined").exists() {
                "Installation cancelled.".into()
            } else {
                format!("Yoru ga Kuru setup did not complete ({status}).")
            },
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Engine {
    Interactive,
    Inno,
    Nsis,
    Factory,
}

fn engine(path: &Path) -> Result<Engine> {
    let mut header = Vec::new();
    fs::File::open(path)?
        .take(4 * 1024 * 1024)
        .read_to_end(&mut header)?;
    let has = |marker: &[u8]| header.windows(marker.len()).any(|w| w == marker);
    // Require engine signatures, not filenames such as setup.exe.
    if has(b"\xef\xbe\xad\xdeNullsoftInst") {
        return Ok(Engine::Nsis);
    }
    if has(b"Inno Setup Setup Data (") || has(b"Inno Setup Messages (") {
        return Ok(Engine::Inno);
    }
    if has_marker(path, "Setup Factory Runtime")? {
        return Ok(Engine::Factory);
    }
    Ok(Engine::Interactive)
}

pub fn launch(
    game: &SteamGame,
    id: &str,
    _root: Option<&Path>,
    _games: &[SteamGame],
    _settings: &Path,
    manual: bool,
) -> Result<bool> {
    let invalid =
        || PatchVaultError::InvalidInput("Installer missing or modified. Prepare it again.".into());
    let receipt = &game
        .installed_patches
        .iter()
        .find(|i| i.receipt.patch_id == id)
        .ok_or_else(invalid)?
        .receipt;
    let rel = receipt.installer.as_deref().ok_or_else(invalid)?;
    if receipt.steam_appid != game.appid
        || !rel.to_lowercase().ends_with(".exe")
        || !receipt.files.iter().any(|f| f.relative_path == rel)
    {
        return Err(invalid());
    }
    let root = Path::new(&game.install_path);
    let base = root.canonicalize()?;
    let folder = if rel == root_installer_name(id) {
        let exe = base.join(rel);
        if receipt.files.len() != 1 || exe.canonicalize()? != exe || !visual_patch(&exe)? {
            return Err(invalid());
        }
        base
    } else {
        let folder = base
            .join("_patchvault_installers")
            .join(crate::steam::sanitize_id(id));
        if folder.canonicalize()? != folder {
            return Err(invalid());
        }
        folder
    };
    for f in &receipt.files {
        let path = root.join(&f.relative_path).canonicalize()?;
        if !path.starts_with(&folder) || Some(sha256_file(&path)?) != f.installed_sha256 {
            return Err(invalid());
        }
    }
    let path = root.join(rel).canonicalize()?;
    check_pe(&path)?;
    let engine = if manual {
        Engine::Interactive
    } else {
        engine(&path)?
    };
    let unattended = engine != Engine::Interactive;
    let prompt = std::env::var_os("PATCHVAULT_PROMPT");
    let helper = std::env::current_exe()?.with_file_name("installer.exe");
    let assisted = cfg!(target_os = "linux")
        && prompt.is_some()
        && helper.is_file()
        && matches!(engine, Engine::Factory | Engine::Nsis);
    #[cfg(target_os = "linux")]
    if assisted
        && engine == Engine::Factory
        && game.appid == 2901150
        && unsafe { libc::geteuid() } != 0
        && receipt
            .files
            .iter()
            .any(|f| f.relative_path == rel && f.installed_sha256.as_deref() == Some(YORU_105))
    {
        return run_yoru(_root.ok_or_else(invalid)?, _games, game, &path).map(|_| true);
    }
    #[cfg(windows)]
    let mut command = Command::new(&path);
    #[cfg(target_os = "macos")]
    let mut command = crate::notproton::installer(_root.ok_or_else(invalid)?, game, &path)?;
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = {
        if unsafe { libc::geteuid() } == 0 {
            return Err(PatchVaultError::InvalidInput(
                "Switch to Desktop Mode and run the installer as your Steam user.".into(),
            ));
        }
        if crate::unifideck::is_shortcut(game.appid) && !crate::unifideck::prefix_ready(game) {
            return Err(PatchVaultError::InvalidInput(
                "Launch this game through UniFiDeck once to link its Proton prefix.".into(),
            ));
        }
        let native = std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| dir.join("protontricks-launch").is_file())
        });
        let mut cmd = if native {
            Command::new("protontricks-launch")
        } else {
            let mut flatpak = Command::new("flatpak");
            flatpak.args(["run", "--command=protontricks-launch"]);
            // Flatpak cannot see Decky's helper or license exchange by default.
            if assisted {
                flatpak.arg(format!("--filesystem={}:ro", helper.display()));
                flatpak.arg(format!(
                    "--filesystem={}",
                    Path::new(prompt.as_ref().unwrap()).display()
                ));
            }
            flatpak.arg("com.github.Matoking.protontricks");
            flatpak
        };
        #[cfg(target_os = "linux")]
        if std::env::var_os("PROTON_VERSION").is_none() {
            if let Some(version) = _root.and_then(|root| prefix_proton(root, game.appid, _games)) {
                cmd.env("PROTON_VERSION", version);
            }
        }
        cmd.args(["--no-term", "--appid", &game.appid.to_string()]);
        if assisted {
            cmd.arg(&helper)
                .arg(&path)
                .arg(root)
                .arg(prompt.as_ref().unwrap());
            if engine == Engine::Nsis {
                cmd.arg("nsis");
            }
            // Honor the original, digest-specific opt-in without sharing it with any other release.
            if engine == Engine::Factory
                && game.appid == 1933660
                && receipt.files.iter().any(|f| {
                    f.relative_path == rel && f.installed_sha256.as_deref() == Some(DEMONS_103)
                })
                && fs::read_to_string(_settings.join("demons-roots-eula.sha256"))
                    .is_ok_and(|s| s.trim() == DEMONS_103)
            {
                cmd.arg("approved");
            }
        } else {
            cmd.arg(&path);
        }
        cmd
    };
    #[cfg(windows)]
    let target = game.install_path.clone();
    #[cfg(not(windows))]
    let target = format!(
        "Z:{}",
        root.canonicalize()?.to_string_lossy().replace('/', "\\")
    );
    if !assisted {
        match engine {
            Engine::Inno => {
                command
                    .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"])
                    .arg(format!("/DIR={target}"));
            }
            Engine::Nsis => {
                command.arg("/S");
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    command.raw_arg(format!("/D={target}"));
                }
                #[cfg(not(windows))]
                command.arg(format!("/D={target}"));
            }
            Engine::Factory => {
                command.args(["/S", "/W"]);
            }
            Engine::Interactive => {}
        }
    }
    let mut child = command
        .current_dir(path.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| PatchVaultError::InvalidInput(format!("Cannot launch installer: {e}")))?;
    if unattended {
        let status = child.wait()?;
        if let Some(dir) = prompt {
            if Path::new(&dir).join("declined").exists() {
                return Err(PatchVaultError::InvalidInput(
                    "Installation cancelled.".into(),
                ));
            }
        }
        if !status.success() {
            return Err(PatchVaultError::InvalidInput(format!(
                "Installer exited with {status}. Check the game before using Open wizard."
            )));
        }
        return Ok(true);
    }
    // Report immediate launcher failures without blocking Steam on an interactive wizard.
    std::thread::sleep(std::time::Duration::from_millis(180));
    if let Some(status) = child.try_wait()? {
        if !status.success() {
            return Err(PatchVaultError::InvalidInput(format!(
                "Installer launcher exited with {status}"
            )));
        }
    }
    Ok(false)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn split_cache_uses_exact_prefix_tool_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let apps = root.join("steamapps");
    let tool = apps.join("common/Proton 9.0 (Beta)");
    let data = apps.join("compatdata/1933660");
    fs::create_dir_all(&tool).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(root.join("appcache/appinfo")).unwrap();
    fs::write(tool.join("proton"), "").unwrap();
    fs::write(
        apps.join("appmanifest_12.acf"),
        r#""AppState" { "appid" "12" "name" "Proton 9.0" "installdir" "Proton 9.0 (Beta)" }"#,
    )
    .unwrap();
    fs::write(
        data.join("config_info"),
        format!("9.0-203\n{}/files/share/fonts/\n", tool.display()),
    )
    .unwrap();
    let games = crate::steam::scan_installed_games(root).unwrap();
    assert_eq!(
        prefix_proton(root, 1933660, &games).as_deref(),
        Some("Proton 9.0")
    );
    assert_eq!(prefix_proton(root, 123, &games), None);
    fs::write(root.join("appcache/appinfo.vdf"), "").unwrap();
    assert_eq!(prefix_proton(root, 1933660, &games), None);
}

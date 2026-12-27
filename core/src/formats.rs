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

pub const ARCHIVES: &[&str] = &[
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".txz", ".tzst", ".tar", ".zip",
    ".7z", ".rar", ".cab",
];
pub fn archive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ARCHIVES.iter().any(|ext| name.ends_with(ext))
}

pub fn seven_zip() -> Result<Command> {
    for name in ["7z", "7zz", "7za"] {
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

fn root_installer_name(id: &str) -> String {
    format!("PatchVault-{}.exe", crate::steam::sanitize_id(id))
}

fn visual_patch(path: &Path) -> Result<bool> {
    has_marker(path, "Created with Visual Patch")
}

fn has_marker(path: &Path, label: &str) -> Result<bool> {
    let marker: Vec<_> = label.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut header = Vec::new();
    fs::File::open(path)?
        .take(1024 * 1024)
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

pub fn launch(game: &SteamGame, id: &str) -> Result<()> {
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
    #[cfg(windows)]
    let mut command = Command::new(&path);
    #[cfg(not(windows))]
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
            flatpak.args([
                "run",
                "--command=protontricks-launch",
                "com.github.Matoking.protontricks",
            ]);
            flatpak
        };
        cmd.args(["--no-term", "--appid", &game.appid.to_string()])
            .arg(&path);
        cmd
    };
    // Setup Factory accepts /S when enabled by the publisher. Other EXEs use
    // incompatible flags. Never apply these switches to arbitrary imports.
    let unattended = matches!(&receipt.download, Some(crate::models::PatchDownload::DirectUrl {url,..})
        if url.starts_with("https://kaguraserver.com/KaguraGames/EN/patch/"))
        && has_marker(&path, "Setup Factory Runtime")?;
    if unattended {
        command.args(["/S", "/W"]);
    }
    let mut child = command
        .current_dir(path.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            PatchVaultError::InvalidInput(format!(
                "Cannot launch installer (Linux requires Protontricks or its Flatpak): {e}"
            ))
        })?;
    if unattended {
        let status = child.wait()?;
        if !status.success() {
            return Err(PatchVaultError::InvalidInput(format!(
                "Publisher installer exited with {status}. Check the game before retrying."
            )));
        }
        return Ok(());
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
    Ok(())
}

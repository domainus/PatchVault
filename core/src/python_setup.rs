//! Run a release's Python installer on disposable files, never on the live game.
use crate::{
    error::{PatchVaultError, Result},
    models::{PatchEntry, SteamGame},
    steam::{backups_dir, sha256_file},
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use walkdir::WalkDir;

fn invalid(message: &str) -> PatchVaultError {
    PatchVaultError::InvalidInput(message.into())
}

fn filename(s: &str) -> bool {
    !s.starts_with('.')
        && s.ends_with(".py")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

// Extract a filename only. Never run a command or arguments copied from release notes.
pub fn entrypoint(notes: &str) -> Result<Option<String>> {
    let mut candidates = std::collections::BTreeSet::new();
    for line in notes.lines() {
        let mut words = line
            .split(|c: char| c.is_whitespace() || c == '`')
            .filter(|w| !w.is_empty());
        while let Some(word) = words.next() {
            let selected = match word {
                "python" | "python3" => words.next().unwrap_or_default().trim_start_matches("./"),
                "apply_patch.py" | "install.py" => word,
                _ => continue,
            };
            if filename(selected) {
                candidates.insert(selected);
            }
        }
    }
    if candidates.len() > 1 {
        return Err(invalid(
            "Multiple Python entry points. Specify python_installer.",
        ));
    }
    Ok(candidates.first().map(|s| s.to_string()))
}

// Only inspect archives explicitly selected through the local import action.
pub fn local_entrypoint(path: &Path) -> Result<Option<String>> {
    if !path.is_file()
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        return Ok(None);
    }
    let zip = zip::ZipArchive::new(fs::File::open(path)?)
        .map_err(|e| PatchVaultError::Archive(format!("Invalid ZIP archive: {e}")))?;
    let mut candidates = zip.file_names().filter_map(|name| {
        let path = Path::new(name);
        let script = path.file_name()?.to_str()?;
        (path.components().count() <= 3 && matches!(script, "install.py" | "apply_patch.py"))
            .then_some(script)
    });
    let first = candidates.next();
    if candidates.next().is_some() {
        return Err(invalid(
            "Multiple Python installers. Review the archive before importing.",
        ));
    }
    Ok(first.map(str::to_owned))
}

#[cfg(target_os = "macos")]
fn mac_python() -> Option<std::path::PathBuf> {
    let output = Command::new("/usr/bin/xcrun")
        .args(["--find", "python3"])
        .output()
        .ok()?;
    let python = Path::new(std::str::from_utf8(&output.stdout).ok()?.trim())
        .canonicalize()
        .ok()?;
    let binary = python
        .parent()?
        .parent()?
        .join("Resources/Python.app/Contents/MacOS/Python");
    binary.is_file().then_some(binary)
}

#[cfg(target_os = "macos")]
pub fn available() -> bool {
    Path::new("/usr/bin/sandbox-exec").is_file() && mac_python().is_some()
}

#[cfg(not(target_os = "macos"))]
pub fn available() -> bool {
    cfg!(target_os = "linux")
        && ["/usr/bin/bwrap", "/usr/bin/python3", "/usr/bin/timeout"]
            .iter()
            .all(|p| Path::new(p).is_file())
}

fn protected(path: &Path) -> bool {
    path.components().any(|part| {
        let name = part.as_os_str().to_string_lossy().to_lowercase();
        name.starts_with('.')
            || name.contains(['\\', ':'])
            || matches!(
                name.as_str(),
                "save"
                    | "saves"
                    | "savedata"
                    | "game.ini"
                    | "options.ini"
                    | "steam_autocloud.vdf"
                    | "_patchvault_installers"
            )
            || name.ends_with(".rgss3a")
            || name.ends_with(".sav")
            || name.ends_with(".rpgsave")
            || name.ends_with(".rvdata2") && name.starts_with("save")
    })
}

// Hash the staged base so a second application starts from the original game.
fn snapshot(
    game: &SteamGame,
    patch: &PatchEntry,
    copy: &Path,
) -> Result<BTreeMap<PathBuf, String>> {
    let root = Path::new(&game.install_path);
    let prior = game
        .installed_patches
        .iter()
        .find(|p| p.receipt.patch_id == patch.id);
    let mut inputs = BTreeMap::new();
    let mut originals = BTreeMap::new();
    if let Some(p) = prior {
        for file in &p.receipt.files {
            let rel = Path::new(&file.relative_path);
            let live = root.join(rel);
            if live.is_symlink() || Some(sha256_file(&live)?) != file.installed_sha256 {
                return Err(invalid(
                    "Installed patch files changed. Review before updating.",
                ));
            }
            originals.insert(rel, file);
        }
    }
    fs::create_dir(copy)?;
    for item in WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| !protected(e.path().strip_prefix(root).unwrap()))
    {
        let item = item.map_err(|e| invalid(&e.to_string()))?;
        let rel = item.path().strip_prefix(root).unwrap();
        if item.file_type().is_dir() {
            fs::create_dir(copy.join(rel))?;
            continue;
        }
        if !item.file_type().is_file() {
            return Err(invalid("Python setup requires regular game files."));
        }
        let source = if let Some(file) = originals.get(rel) {
            if !file.overwritten {
                continue;
            }
            let backup = backups_dir(root, &patch.id).join(rel);
            if Some(sha256_file(&backup)?) != file.original_sha256 {
                return Err(invalid("Original backup changed."));
            }
            backup
        } else {
            item.path().to_owned()
        };
        let dest = copy.join(rel);
        fs::copy(source, &dest)?;
        inputs.insert(rel.to_owned(), sha256_file(&dest)?);
    }
    Ok(inputs)
}

#[cfg(target_os = "macos")]
fn run(package: &Path, script: &str, copy: &Path, verify: bool) -> Result<()> {
    let python = mac_python()
        .ok_or_else(|| invalid("Install Apple's command line tools for Python setup."))?;
    let framework = python
        .ancestors()
        .nth(5)
        .ok_or_else(|| invalid("Missing Python framework"))?;
    let package = package.canonicalize()?;
    let copy = copy.canonicalize()?;
    let mut profile = include_str!("python.sb").to_string();
    if !verify {
        profile.push_str(r#"(allow file-write* (subpath (param "GAME")))"#);
    }
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.env_clear().current_dir(&package);
    for (key, value) in [
        ("PYTHON", python.as_path()),
        ("DEVELOPER", framework),
        ("PACKAGE", &package),
        ("GAME", &copy),
    ] {
        command.arg("-D").arg(format!("{key}={}", value.display()));
    }
    command
        .arg("-p")
        .arg(profile)
        .arg(&python)
        .arg("-BEsS")
        .arg(package.join(script))
        .arg(&copy)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if verify {
        command.arg("--verify");
    }
    let mut child = command.spawn()?;
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(invalid(
                    "Sandboxed Python patch setup or verification failed.",
                ))
            };
        }
        if start.elapsed().as_secs() >= 120 {
            let _ = child.kill();
            child.wait()?;
            return Err(invalid("Python patch setup timed out."));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(not(target_os = "macos"))]
fn run(package: &Path, script: &str, copy: &Path, verify: bool) -> Result<()> {
    let mut command = Command::new("/usr/bin/timeout");
    command
        .env_clear()
        .args([
            "-k",
            "5",
            "120",
            "/usr/bin/bwrap",
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ])
        .arg(package)
        .arg("/patch")
        .arg(if verify { "--ro-bind" } else { "--bind" })
        .arg(copy)
        .args([
            "/game",
            "--chdir",
            "/patch",
            "/usr/bin/python3",
            "-B",
            "-E",
            "-s",
            "-S",
        ])
        .arg(format!("/patch/{script}"))
        .arg("/game")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if verify {
        command.arg("--verify");
    }
    if !command.status()?.success() {
        return Err(invalid(if verify {
            "The Python installer could not verify its output."
        } else {
            "Isolated Python setup failed. Check the game edition, Python 3 and bubblewrap."
        }));
    }
    Ok(())
}

pub fn prepare(
    game: &SteamGame,
    patch: &PatchEntry,
    package: &Path,
    stage: &Path,
) -> Result<PathBuf> {
    if !available() {
        return Err(invalid(
            "Isolated Python setup requires Apple command line tools and sandbox-exec on macOS, or Python 3 and bubblewrap on Linux.",
        ));
    }
    let script = patch
        .install_rules
        .python_installer
        .as_deref()
        .unwrap_or_default();
    if !filename(script)
        || !package.join(script).is_file()
        || patch.sha256.as_ref().is_none_or(|h| h.len() != 64)
        || patch.install_rules.target_subdir.is_some()
        || !patch.install_rules.delete_files.is_empty()
    {
        return Err(invalid(
            "Python setup needs one verified installer and no deletion or target overrides.",
        ));
    }
    let root = Path::new(&game.install_path);
    if stage.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(invalid(
            "Python setup needs a staging directory outside the game.",
        ));
    }
    if root.join(".patchvault").is_symlink()
        || root.join(".patchvault/backups").is_symlink()
        || root.join(".patchvault/receipts").is_symlink()
        || backups_dir(root, &patch.id).is_symlink()
    {
        return Err(invalid(
            "Linked patch metadata cannot be used for Python setup.",
        ));
    }
    if root.join("Game.rgss3a").exists() || root.join(".tr_patch_backup").exists() {
        return Err(invalid(
            "This edition or pre-existing installation requires manual review.",
        ));
    }
    let copy = stage.join("game-copy");
    let mut inputs = snapshot(game, patch, &copy)?;
    run(package, script, &copy, false)?;
    let code = fs::read_to_string(package.join(script))?;
    if code.contains("\"--verify\"") || code.contains("'--verify'") {
        run(package, script, &copy, true)?;
    }
    let output = stage.join("python-output");
    fs::create_dir(&output)?;
    let mut changed = 0;
    for item in WalkDir::new(&copy).min_depth(1) {
        let item = item.map_err(|e| invalid(&e.to_string()))?;
        let rel = item.path().strip_prefix(&copy).unwrap();
        if item.file_type().is_dir() {
            continue;
        }
        if !item.file_type().is_file() || rel.to_str().is_none() {
            return Err(invalid("Unsafe Python installer output."));
        }
        if rel.starts_with(".tr_patch_backup") {
            continue;
        }
        if protected(rel) {
            return Err(invalid("Installer wrote reserved files or saves."));
        }
        let hash = sha256_file(item.path())?;
        let before = inputs.remove(rel);
        if before.as_ref() == Some(&hash) {
            continue;
        }
        let target = root.join(rel);
        if target.is_symlink() || target.is_dir() {
            return Err(invalid("Invalid Python setup destination."));
        }
        let prior = game
            .installed_patches
            .iter()
            .find(|p| p.receipt.patch_id == patch.id)
            .and_then(|p| {
                p.receipt
                    .files
                    .iter()
                    .find(|f| Path::new(&f.relative_path) == rel)
            });
        let expected = prior
            .and_then(|file| file.installed_sha256.as_ref())
            .or(before.as_ref());
        let current = target
            .try_exists()?
            .then(|| sha256_file(&target))
            .transpose()?;
        if expected != current.as_ref() {
            return Err(invalid("Game files changed during Python setup."));
        }
        let dest = output.join(rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::rename(item.path(), dest)?;
        changed += 1;
    }
    if !inputs.is_empty() || changed == 0 {
        return Err(invalid(
            "Python setup removed files or produced no changes.",
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_is_never_executed_as_text() {
        assert_eq!(
            entrypoint("python3 ./setup_game.py /path/to/game")
                .unwrap()
                .as_deref(),
            Some("setup_game.py")
        );
        assert!(entrypoint("python3 ../other.py").unwrap().is_none());
        assert!(entrypoint(
            "python3 a.py
python3 b.py"
        )
        .is_err());
        assert!(entrypoint("python3 -c code").unwrap().is_none());
        assert!(entrypoint("python3 bad.py;").unwrap().is_none());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn mac_sandbox_restricts_install_and_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("game");
    let package = tmp.path().join("package");
    fs::create_dir(&game).unwrap();
    fs::create_dir(&package).unwrap();
    fs::write(tmp.path().join("private"), b"untouched").unwrap();
    fs::write(
        package.join("test.py"),
        r#"
import pathlib, sys
game = pathlib.Path(sys.argv[1])
try: (game.parent / 'private').read_bytes()
except PermissionError: pass
else: raise AssertionError()
if '--verify' in sys.argv:
    assert (game / 'file').read_text() == 'ok'
    try: (game / 'file').write_text('bad')
    except PermissionError: pass
    else: raise AssertionError()
else: (game / 'file').write_text('ok')
"#,
    )
    .unwrap();
    run(&package, "test.py", &game, false).unwrap();
    run(&package, "test.py", &game, true).unwrap();
}

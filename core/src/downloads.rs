//! The user's default browser owns the session. Only completed local files are offered.
use crate::error::{PatchVaultError, Result};
use serde::Serialize;
use std::{
    env, fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Serialize)]
pub struct Download {
    name: String,
    path: String,
    size: u64,
    changed: u64,
}

fn directory() -> Result<std::path::PathBuf> {
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .ok_or_else(|| PatchVaultError::InvalidInput("No user home folder".into()))?;
    let mut dir = std::path::PathBuf::from(&home).join("Downloads");
    #[cfg(target_os = "linux")]
    if let Ok(out) = std::process::Command::new("xdg-user-dir")
        .arg("DOWNLOAD")
        .output()
    {
        let value = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if out.status.success()
            && value.is_absolute()
            && value != Path::new(&home)
            && value.parent().is_some()
        {
            dir = value;
        }
    }
    Ok(dir)
}

pub fn verified_copy(filename: &str, digest: &str) -> Option<std::path::PathBuf> {
    let dir = directory().ok()?;
    if Path::new(filename).file_name()?.to_str()? != filename {
        return None;
    }
    [filename.to_owned(), filename.replace(' ', "_")]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|file| {
            file.symlink_metadata().is_ok_and(|m| m.is_file())
                && crate::steam::sha256_file(file).is_ok_and(|hash| hash == digest)
        })
}

pub fn recent(since: u64) -> Result<Vec<Download>> {
    scan(&directory()?, since, SystemTime::now(), None)
}

pub fn kagura(appid: u32, title: &str) -> Result<Vec<Download>> {
    scan(&directory()?, 0, SystemTime::now(), Some((appid, title)))
}

fn scan(
    dir: &Path,
    since: u64,
    now: SystemTime,
    game: Option<(u32, &str)>,
) -> Result<Vec<Download>> {
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let start = Duration::from_millis(since).max(now.saturating_sub(Duration::from_secs(3600)));
    let mut files = vec![];
    for entry in fs::read_dir(dir)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if game.is_some_and(|(appid, title)| !crate::kagura::matches_download(appid, title, &name))
        {
            continue;
        }
        if name.starts_with('.')
            || !(crate::formats::archive(&name) || name.to_ascii_lowercase().ends_with(".exe"))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_file()
            || meta.len() == 0
            || dir.join(format!("{name}.part")).exists()
            || dir.join(format!("{name}.crdownload")).exists()
        {
            continue;
        }
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec() as u32)
        };
        #[cfg(not(unix))]
        let changed = [meta.created(), meta.modified()]
            .into_iter()
            .flatten()
            .max()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        if (game.is_none() && changed < start)
            || now.saturating_sub(changed) < Duration::from_secs(2)
        {
            continue;
        }
        files.push(Download {
            name,
            path: entry.path().to_string_lossy().into_owned(),
            size: meta.len(),
            changed: changed.as_millis() as u64,
        });
    }
    files.sort_by_key(|file| std::cmp::Reverse(file.changed));
    files.truncate(12);
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_kagura_downloads_must_match_and_be_complete() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for name in [
            "Moon EN Patch v1.01.exe",
            "Moon EN Patch v1.02.exe",
            "Moon EN Patch v1.02.exe.part",
            "Moon 2 EN Patch.exe",
        ] {
            fs::write(dir.join(name), "test").unwrap();
        }
        let later = SystemTime::now() + Duration::from_secs(7200);
        let files = scan(dir, 0, later, Some((42, "Moon"))).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "Moon EN Patch v1.01.exe");
    }
    #[test]
    fn only_recent_finished_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for name in [
            "patch.ZIP",
            "patch.exe",
            "unfinished.zip",
            "unfinished.zip.part",
            "new.7z.crdownload",
            ".hidden.zip",
            "note.txt",
        ] {
            fs::write(dir.join(name), "test").unwrap();
        }
        fs::write(dir.join("empty.7z"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("patch.ZIP"), dir.join("link.zip")).unwrap();
        let now = SystemTime::now();
        let later = now + Duration::from_secs(4);
        let mut names: Vec<_> = scan(dir, 0, later, None)
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        names.sort();
        assert_eq!(names, ["patch.ZIP", "patch.exe"]);
        assert!(scan(dir, 0, now + Duration::from_secs(3700), None)
            .unwrap()
            .is_empty());
        assert!(scan(
            dir,
            later.duration_since(UNIX_EPOCH).unwrap().as_millis() as u64,
            later,
            None
        )
        .unwrap()
        .is_empty());
    }
}

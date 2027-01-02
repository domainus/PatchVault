//! Read UniFiDeck v3 metadata without updating shortcuts or creating prefixes.
use crate::models::SteamGame;
use crate::steam::inspect_game_receipts;
use std::{collections::BTreeSet, fs, path::Path};

pub fn is_shortcut(id: u32) -> bool {
    id & 0x8000_0000 != 0
}

pub fn append(root: &Path, steam: &Path, games: &mut Vec<SteamGame>, seen: &mut BTreeSet<u32>) {
    let Ok(map) = fs::read_to_string(root.join("games.map")) else {
        return;
    };
    let Some(registry) = fs::read(root.join("shortcuts_registry.json"))
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
    else {
        return;
    };
    for line in map.lines().filter(|l| !l.starts_with('#')) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let mut fields = value.split('\t');
        let (Some(exe), Some(cwd), Some(signed), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(id) = signed.parse::<i32>() else {
            continue;
        };
        let appid = id as u32;
        let row = &registry[key];
        if !is_shortcut(appid)
            || row["appid_unsigned"].as_u64() != Some(appid as u64)
            || row["appid"].as_i64() != Some(id as i64)
        {
            continue;
        }
        let Some(title) = row["title"].as_str().filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        let exe = Path::new(exe);
        let cwd = Path::new(cwd);
        if !exe.is_absolute()
            || !cwd.is_absolute()
            || !exe.is_file()
            || !exe
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        {
            continue;
        }
        let (Ok(exe), Ok(cwd)) = (exe.canonicalize(), cwd.canonicalize()) else {
            continue;
        };
        let Some(path) = exe.parent() else { continue };
        if !path.starts_with(&cwd) || path.parent().is_none() || !seen.insert(appid) {
            continue;
        }
        games.push(SteamGame {
            appid,
            name: title.to_owned(),
            install_dir: path.file_name().unwrap().to_string_lossy().into_owned(),
            install_path: path.to_string_lossy().into_owned(),
            library_path: steam.to_string_lossy().into_owned(),
            buildid: None,
            dlsite_id: key.strip_prefix("dlsite:").map(str::to_ascii_uppercase),
            size_on_disk: 0,
            installed_patches: inspect_game_receipts(path, None),
            available_patches: vec![],
        });
    }
}

pub fn prefix_ready(game: &SteamGame) -> bool {
    let bridge = Path::new(&game.library_path)
        .join("steamapps/compatdata")
        .join(game.appid.to_string());
    bridge.is_symlink() && bridge.join("pfx/drive_c").is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn honors_signed_id_and_nested_executable() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let game = root.join("folder=1");
        fs::create_dir(&game).unwrap();
        let exe = game.join("Game.exe");
        fs::write(&exe, b"test").unwrap();
        fs::write(root.join("games.map"),format!("dlsite:RJ115697={}\t{}\t-10\nxcloud:2=xcloud\thttps://example.com\t-9\ngog:3={}\t{}\t-12\n",exe.display(),root.display(),exe.display(),root.display())).unwrap();
        fs::write(root.join("shortcuts_registry.json"),r#"{"dlsite:RJ115697":{"title":"Example","appid":-10,"appid_unsigned":4294967286},"gog:3":{"title":"Wrong","appid":-11,"appid_unsigned":4294967285}}"#).unwrap();
        let mut games = vec![];
        append(root, root, &mut games, &mut BTreeSet::new());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].appid, 4294967286);
        assert_eq!(games[0].dlsite_id.as_deref(), Some("RJ115697"));
        assert_eq!(
            Path::new(&games[0].install_path),
            game.canonicalize().unwrap()
        );
        assert!(!prefix_ready(&games[0]));
    }
}

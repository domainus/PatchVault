use crate::error::{PatchVaultError, Result};
use crate::models::{InstallReceipt, InstalledPatchStatus, PatchIntegrityState, SteamGame};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Minimal recursive Valve KeyValues (VDF/ACF) node.
#[derive(Debug, Clone)]
pub enum VdfValue {
    Str(String),
    Map(BTreeMap<String, VdfValue>),
}

impl VdfValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            Self::Map(_) => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<String, VdfValue>> {
        match self {
            Self::Map(m) => Some(m),
            Self::Str(_) => None,
        }
    }

    pub fn get_ci(&self, key: &str) -> Option<&VdfValue> {
        let map = self.as_map()?;
        if let Some(v) = map.get(key) {
            return Some(v);
        }
        let lower = key.to_ascii_lowercase();
        map.iter()
            .find(|(k, _)| k.to_ascii_lowercase() == lower)
            .map(|(_, v)| v)
    }
}

pub fn parse_vdf(input: &str) -> Result<VdfValue> {
    let tokens = tokenize_vdf(input);
    let mut idx = 0;
    let map = parse_vdf_map(&tokens, &mut idx, false)?;
    Ok(VdfValue::Map(map))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Str(String),
    LBrace,
    RBrace,
}

fn tokenize_vdf(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // Line comment //
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        match c {
            '{' => {
                tokens.push(Token::LBrace);
                i += 1;
            }
            '}' => {
                tokens.push(Token::RBrace);
                i += 1;
            }
            '"' => {
                i += 1;
                let mut buf = String::new();
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        match chars[i] {
                            'n' => buf.push('\n'),
                            't' => buf.push('\t'),
                            '\\' => buf.push('\\'),
                            '"' => buf.push('"'),
                            other => buf.push(other),
                        }
                    } else {
                        buf.push(chars[i]);
                    }
                    i += 1;
                }
                if i < chars.len() && chars[i] == '"' {
                    i += 1;
                }
                tokens.push(Token::Str(buf));
            }
            _ => {
                let mut buf = String::new();
                while i < chars.len()
                    && !chars[i].is_whitespace()
                    && chars[i] != '{'
                    && chars[i] != '}'
                    && chars[i] != '"'
                {
                    buf.push(chars[i]);
                    i += 1;
                }
                tokens.push(Token::Str(buf));
            }
        }
    }
    tokens
}

fn parse_vdf_map(
    tokens: &[Token],
    idx: &mut usize,
    expect_closing_brace: bool,
) -> Result<BTreeMap<String, VdfValue>> {
    let mut map = BTreeMap::new();
    while *idx < tokens.len() {
        match &tokens[*idx] {
            Token::RBrace => {
                *idx += 1;
                return Ok(map);
            }
            Token::Str(key) => {
                let key = key.clone();
                *idx += 1;
                if *idx >= tokens.len() {
                    break;
                }
                match &tokens[*idx] {
                    Token::LBrace => {
                        *idx += 1;
                        let child = parse_vdf_map(tokens, idx, true)?;
                        map.insert(key, VdfValue::Map(child));
                    }
                    Token::Str(val) => {
                        map.insert(key, VdfValue::Str(val.clone()));
                        *idx += 1;
                    }
                    Token::RBrace => {
                        return Err(PatchVaultError::Steam(format!(
                            "Unexpected closing brace after VDF key '{key}'"
                        )));
                    }
                }
            }
            Token::LBrace => {
                return Err(PatchVaultError::Steam(
                    "Unexpected opening brace in VDF".into(),
                ));
            }
        }
    }
    if expect_closing_brace {
        return Err(PatchVaultError::Steam(
            "Unterminated VDF section (missing '}')".into(),
        ));
    }
    Ok(map)
}

/// Auto-detect the local Steam installation root across SteamOS, Linux, Windows, and macOS.
pub fn detect_steam_root(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = override_path {
        let candidate = PathBuf::from(p);
        // Millennium on macOS can supply the client bundle's executable folder.
        #[cfg(target_os = "macos")]
        if !candidate.join("steamapps").is_dir()
            && candidate.components().any(|c| {
                matches!(
                    c.as_os_str().to_str(),
                    Some("Steam.AppBundle" | "Steam.app" | "Contents")
                )
            })
        {
            return candidate
                .ancestors()
                .find(|p| p.join("steamapps").is_dir())
                .map(Path::to_path_buf)
                .or_else(|| detect_steam_root(None));
        }
        if candidate.join("steamapps").exists() || candidate.exists() {
            return Some(candidate);
        }
    }
    if let Ok(env_root) = std::env::var("STEAM_DIR") {
        let p = PathBuf::from(env_root);
        if p.join("steamapps").exists() {
            return Some(p);
        }
    }

    let mut candidates = Vec::new();
    #[cfg(target_os = "windows")]
    {
        candidates.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
        candidates.push(PathBuf::from(r"C:\Program Files\Steam"));
        if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
            candidates.push(PathBuf::from(pf86).join("Steam"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("Steam"),
            );
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            candidates.push(h.join(".local/share/Steam"));
            candidates.push(h.join(".steam/steam"));
            candidates.push(h.join(".steam/root"));
            candidates.push(h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
            candidates.push(h.join("snap/steam/common/.local/share/Steam"));
        }
    }

    candidates
        .into_iter()
        .find(|p| p.join("steamapps").exists())
}

/// Discover all Steam library folders from `steamapps/libraryfolders.vdf`.
pub fn discover_library_folders(steam_root: &Path) -> Result<Vec<PathBuf>> {
    let mut libraries = Vec::new();
    if steam_root.join("steamapps").exists() {
        libraries.push(steam_root.to_path_buf());
    }

    let vdf_path = steam_root.join("steamapps").join("libraryfolders.vdf");
    if !vdf_path.exists() {
        return Ok(libraries);
    }

    let content = fs::read_to_string(&vdf_path)?;
    let parsed = parse_vdf(&content)?;
    if let Some(root_section) = parsed.get_ci("libraryfolders").and_then(|v| v.as_map()) {
        for (key, val) in root_section {
            if !key.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let maybe_path = match val {
                VdfValue::Str(s) => Some(s.as_str()),
                VdfValue::Map(_) => val.get_ci("path").and_then(|p| p.as_str()),
            };
            if let Some(path_str) = maybe_path {
                let lib_path = PathBuf::from(path_str);
                if lib_path.join("steamapps").exists()
                    && !libraries
                        .iter()
                        .any(|existing| same_path(existing, &lib_path))
                {
                    libraries.push(lib_path);
                }
            }
        }
    }

    Ok(libraries)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Scan all discovered Steam libraries for installed games (`appmanifest_*.acf`).
pub fn scan_installed_games(steam_root: &Path) -> Result<Vec<SteamGame>> {
    let libraries = discover_library_folders(steam_root)?;
    let mut games = Vec::new();
    let mut seen_appids = std::collections::BTreeSet::new();

    for lib in libraries {
        let steamapps = lib.join("steamapps");
        let entries = match fs::read_dir(&steamapps) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            if !name_str.starts_with("appmanifest_") || !name_str.ends_with(".acf") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(parsed) = parse_vdf(&raw) else {
                continue;
            };
            let Some(app_state) = parsed.get_ci("AppState") else {
                continue;
            };
            let Some(appid) = app_state
                .get_ci("appid")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            if !seen_appids.insert(appid) {
                continue;
            }
            let name = app_state
                .get_ci("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Game")
                .to_string();
            let install_dir = app_state
                .get_ci("installdir")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if install_dir.is_empty() {
                continue;
            }
            let install_path = steamapps.join("common").join(&install_dir);
            let buildid = app_state
                .get_ci("buildid")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let size_on_disk = app_state
                .get_ci("SizeOnDisk")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);

            let installed_patches = inspect_game_receipts(&install_path, buildid.as_deref());

            games.push(SteamGame {
                appid,
                name,
                install_dir,
                install_path: install_path.to_string_lossy().to_string(),
                library_path: lib.to_string_lossy().to_string(),
                buildid,
                dlsite_id: None,
                size_on_disk,
                installed_patches,
                available_patches: Vec::new(),
            });
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        let data = home.join(".local/share");
        if same_path(steam_root, &data.join("Steam"))
            || same_path(steam_root, &home.join(".steam/steam"))
            || (cfg!(target_os = "macos")
                && same_path(steam_root, &home.join("Library/Application Support/Steam")))
        {
            crate::unifideck::append(
                &data.join("unifideck"),
                steam_root,
                &mut games,
                &mut seen_appids,
            );
        }
    }
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(games)
}

pub fn receipts_dir(game_dir: &Path) -> PathBuf {
    game_dir.join(".patchvault").join("receipts")
}

pub fn backups_dir(game_dir: &Path, patch_id: &str) -> PathBuf {
    game_dir
        .join(".patchvault")
        .join("backups")
        .join(sanitize_id(patch_id))
}

pub fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Inspect `.patchvault/receipts/*.json` in a game directory and verify live file integrity.
pub fn inspect_game_receipts(
    game_dir: &Path,
    current_buildid: Option<&str>,
) -> Vec<InstalledPatchStatus> {
    let dir = receipts_dir(game_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut statuses = Vec::new();
    for entry in entries.flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(receipt) = serde_json::from_str::<InstallReceipt>(&raw) else {
            continue;
        };
        // Older staged receipts tracked only the EXE. Verify actual game output too.
        let mut verification_rules = receipt.install_rules.clone();
        if receipt.installer.is_some() {
            let fingerprints: &[(&str, &str)] =
                match (receipt.steam_appid, receipt.payload_sha256.as_deref()) {
                    (2901150, Some(crate::formats::YORU_105)) => &[
                        (
                            "NightRemasterPact2.afa",
                            "42092d8ec886a35c0c894594e0f7c227afaf120ed949dca416f395f2c59fd50e",
                        ),
                        (
                            "NightRemaster.ain",
                            "cb4b362ebeff7a0591c10258f4fc7533068914e9ef0343f1d7d116fa5e0d5006",
                        ),
                        (
                            "version.txt",
                            "00fef940a6aaf1e03dc157bcb46b818823ad5b5928a9011d7006809f08931eb4",
                        ),
                    ],
                    (1933660, Some(crate::formats::DEMONS_103)) => &[
                        (
                            "www/data/CommonEvents.json",
                            "3d83eee34dc3213de63cf2e76db281363101cc6253f71a71afc864c9e65c1287",
                        ),
                        (
                            "www/data/System.json",
                            "4d6e370a2c1e2800ab21bfd15709165d2f7d560f1da5ad13a836cf20e2d7ffad",
                        ),
                        (
                            "www/js/plugins.js",
                            "a2ae2025e28a8cd9c15c787939b8360124f108a9155aeebbf11274cad473b033",
                        ),
                    ],
                    _ => &[],
                };
            for &(file, hash) in fingerprints {
                verification_rules
                    .installed_sha256
                    .insert(file.into(), hash.into());
            }
        }
        let mut modified_files = Vec::new();
        for tracked in &receipt.files {
            let full = game_dir.join(&tracked.relative_path);
            if tracked.deleted {
                if full.exists() {
                    modified_files.push(tracked.relative_path.clone());
                }
            } else if !full.exists() {
                modified_files.push(tracked.relative_path.clone());
            } else if let Some(expected) = &tracked.installed_sha256 {
                if let Ok(actual) = sha256_file(&full) {
                    if &actual != expected {
                        modified_files.push(tracked.relative_path.clone());
                    }
                }
            }
        }
        let build_changed = match (&receipt.steam_buildid, current_buildid) {
            (Some(old), Some(cur)) => old != cur,
            _ => false,
        };
        let state = if !modified_files.is_empty() {
            PatchIntegrityState::FilesModified
        } else if build_changed {
            PatchIntegrityState::SteamUpdated
        } else {
            PatchIntegrityState::Healthy
        };
        statuses.push(InstalledPatchStatus {
            installer_verified: receipt.installer.is_some()
                && matches!(
                    crate::detection::fingerprint(game_dir, &verification_rules),
                    Ok(Some(_))
                ),
            receipt,
            state,
            modified_files,
            update_available: false,
            latest_version: None,
        });
    }
    statuses.sort_by(|a, b| a.receipt.patch_name.cmp(&b.receipt.patch_name));
    statuses
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_modern_libraryfolders_and_appmanifest() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("Steam");
        let steamapps = root.join("steamapps");
        let sd_lib = tmp.path().join("SDCardLibrary");
        fs::create_dir_all(steamapps.join("common/TestVN")).unwrap();
        fs::create_dir_all(sd_lib.join("steamapps/common/OtherVN")).unwrap();

        let vdf = format!(
            r#""libraryfolders"
{{
    "0"
    {{
        "path"      "{}"
        "apps"
        {{
            "123456" "1000"
        }}
    }}
    "1"
    {{
        "path"      "{}"
    }}
}}"#,
            root.display().to_string().replace('\\', "\\\\"),
            sd_lib.display().to_string().replace('\\', "\\\\")
        );
        fs::write(steamapps.join("libraryfolders.vdf"), vdf).unwrap();

        fs::write(
            steamapps.join("appmanifest_123456.acf"),
            r#""AppState"
{
    "appid"      "123456"
    "name"       "Test Visual Novel"
    "installdir" "TestVN"
    "buildid"    "998877"
    "SizeOnDisk" "2048000"
}"#,
        )
        .unwrap();

        fs::write(
            sd_lib.join("steamapps/appmanifest_654321.acf"),
            r#""AppState"
{
    "appid"      "654321"
    "name"       "SD Card Visual Novel"
    "installdir" "OtherVN"
    "buildid"    "112233"
    "SizeOnDisk" "512000"
}"#,
        )
        .unwrap();

        let games = scan_installed_games(&root).unwrap();
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].appid, 654321);
        assert_eq!(games[0].name, "SD Card Visual Novel");
        assert_eq!(games[1].appid, 123456);
        assert_eq!(games[1].buildid.as_deref(), Some("998877"));
    }
}

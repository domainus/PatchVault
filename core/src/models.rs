use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Supported patch categories (18+ restoration, English fan translation, combined, or general mod).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatchCategory {
    #[serde(rename = "adult_18", alias = "adult18")]
    Adult18,
    EnglishTranslation,
    AdultAndEnglishTl,
    AppendDisk,
    Restoration,
    Mod,
}

/// Supported patch source providers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatchSourceKind {
    CatalogFeed,
    GithubRepo,
    JastUsa,
    KaguraGames,
    Shiravune,
    Nekonyan,
    Denpasoft,
    MangaGamer,
    ArchiveOrg,
    LocalArchive,
    DirectUrl,
}

/// Supported storefront / platform accounts for authenticated patch access.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AccountProvider {
    JastUsa,
    Johren,
    Denpasoft,
    MangaGamer,
    Github,
    Custom,
}

impl AccountProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::JastUsa => "jast_usa",
            Self::Johren => "johren",
            Self::Denpasoft => "denpasoft",
            Self::MangaGamer => "manga_gamer",
            Self::Github => "github",
            Self::Custom => "custom",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::JastUsa => "JAST USA",
            Self::Johren => "Johren / Shiravune",
            Self::Denpasoft => "Denpasoft",
            Self::MangaGamer => "MangaGamer",
            Self::Github => "GitHub",
            Self::Custom => "Custom",
        }
    }

    pub fn default_domains(&self) -> Vec<String> {
        match self {
            Self::JastUsa => vec!["jastusa.com".into(), "app.jaststore.com".into()],
            Self::Johren => vec!["johren.games".into(), "shiravune.com".into()],
            Self::Denpasoft => vec!["denpasoft.com".into()],
            Self::MangaGamer => vec!["mangagamer.com".into()],
            Self::Github => vec!["github.com".into(), "api.github.com".into(), "objects.githubusercontent.com".into()],
            Self::Custom => vec![],
        }
    }
}

/// Stored credential (saved with 0600 permissions; secrets are never echoed back to UI).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredAccount {
    pub provider: AccountProvider,
    pub label: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub customer_id: Option<String>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub cookie_header: Option<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

/// Sanitized account view returned to Decky / Millennium UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSummary {
    pub provider: AccountProvider,
    pub display_name: String,
    pub label: String,
    pub email: Option<String>,
    pub signed_in: bool,
    pub auth_kind: String,
    pub domains: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

/// How an archive or file is laid out relative to the Steam game's install root.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InstallRules {
    #[serde(default)]
    pub python_installer: Option<String>,
    /// Paths relative to the game root and their expected SHA-256 after installation.
    #[serde(default)]
    pub installed_sha256: std::collections::BTreeMap<String,String>,
    /// Subdirectory inside the archive to extract (e.g. "patch/" or "www/").
    #[serde(default)]
    pub archive_subpath: Option<String>,
    /// Number of leading path components to strip from archive entries.
    /// If None, PatchVault auto-strips a single wrapper directory when safe.
    #[serde(default)]
    pub strip_components: Option<usize>,
    /// Target subdirectory inside the Steam game folder (default: game root).
    #[serde(default)]
    pub target_subdir: Option<String>,
    /// Relative file paths inside the game directory to remove (backed up first for rollback).
    #[serde(default)]
    pub delete_files: Vec<String>,
    /// Optional Proton/Wine DLL overrides needed by proxy-DLL patches (e.g. ["d3d11=n,b", "version=n,b"]).
    #[serde(default)]
    pub dll_overrides: Vec<String>,
    /// Optional human-readable Steam launch options hint (e.g. `WINEDLLOVERRIDES="version=n,b" %command%`).
    #[serde(default)]
    pub launch_options_hint: Option<String>,
}

/// Download/acquisition specification for a patch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PatchDownload {
    /// Direct HTTP(S) URL (optionally authenticated via stored account for matching domain).
    DirectUrl {
        url: String,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        requires_account: Option<AccountProvider>,
    },
    /// GitHub release asset (resolved dynamically or directly).
    GithubRelease {
        owner: String,
        repo: String,
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        asset_name: Option<String>,
        #[serde(default)]
        download_url: Option<String>,
    },
    /// JAST USA account-owned patch link (generates signed URL via JAST API v2).
    JastLink {
        game_id: i64,
        game_link_id: i64,
        #[serde(default)]
        product_name: Option<String>,
        #[serde(default)]
        label: Option<String>,
    },
    /// Local file/archive/directory on disk.
    LocalPath {
        path: String,
    },
    /// Portal-only reference where the user needs to sign in or obtain the file externally.
    ExternalPortal {
        page_url: String,
        #[serde(default)]
        instructions: Option<String>,
        #[serde(default)]
        requires_account: Option<AccountProvider>,
    },
}

/// A single patch entry available from a catalog feed, GitHub repo, or signed-in storefront.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchEntry {
    pub id: String,
    /// Associated Steam AppID (0 or None for unbound personal/JAST patches until matched).
    #[serde(default)]
    pub steam_appid: Option<u32>,
    pub game_title: String,
    pub patch_name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub publisher: String,
    pub source_kind: PatchSourceKind,
    #[serde(default)]
    pub source_label: String,
    #[serde(default)]
    pub category: Option<PatchCategory>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub download: PatchDownload,
    #[serde(default)]
    pub install_rules: InstallRules,
}

/// JSON feed document hosted on GitHub or any HTTPS URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogFeedDocument {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub maintainer: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub patches: Vec<PatchEntry>,
}

fn default_schema_version() -> u32 {
    1
}

/// Per-repository `patchvault.json` manifest placed in a user's public GitHub patch repo.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoPatchManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub steam_appid: Option<u32>,
    pub game_title: String,
    pub patch_name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub category: Option<PatchCategory>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub asset_pattern: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub install_rules: InstallRules,
}

/// A subscribed catalog feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedSubscription {
    pub name: String,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// A GitHub user/org to auto-discover public patch repositories from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubUserSource {
    pub username: String,
    /// Optional GitHub topic filter (e.g. "patchvault" or "steam-patch"). Empty scans repos with `patchvault.json`.
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// An explicit GitHub repository (`owner/repo`) hosting a patch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubRepoSource {
    pub owner: String,
    pub repo: String,
    #[serde(default)]
    pub steam_appid_override: Option<u32>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Persisted user configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchVaultConfig {
    #[serde(default)]
    pub steam_root_override: Option<String>,
    #[serde(default)]
    pub feeds: Vec<FeedSubscription>,
    #[serde(default)]
    pub github_users: Vec<GithubUserSource>,
    #[serde(default)]
    pub github_repos: Vec<GithubRepoSource>,
    #[serde(default = "default_true")]
    pub vndb_lookup_enabled: bool,
    #[serde(default)]
    pub delete_verified_installers: bool,
    /// Optional explicit mapping from JAST gameId -> Steam AppID.
    #[serde(default)]
    pub jast_appid_map: BTreeMap<String, u32>,
}

impl Default for PatchVaultConfig {
    fn default() -> Self {
        Self {
            steam_root_override: None,
            feeds: Vec::new(),
            github_users: Vec::new(),
            github_repos: Vec::new(),
            vndb_lookup_enabled: true,
            delete_verified_installers: false,
            jast_appid_map: BTreeMap::new(),
        }
    }
}

/// Record of one file affected during patch installation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedFile {
    pub relative_path: String,
    /// True if an original file existed and was backed up before overwrite.
    pub overwritten: bool,
    /// True if the original file was deleted (and backed up).
    #[serde(default)]
    pub deleted: bool,
    /// SHA-256 of the installed file (None if deleted).
    #[serde(default)]
    pub installed_sha256: Option<String>,
    /// SHA-256 of the backed-up original file (if overwritten or deleted).
    #[serde(default)]
    pub original_sha256: Option<String>,
}

/// Per-patch receipt stored inside `<game_dir>/.patchvault/receipts/<patch_id>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallReceipt {
    #[serde(default)]
    pub installer: Option<String>,
    #[serde(default)]
    pub detected: bool,
    pub patch_id: String,
    pub patch_name: String,
    pub version: String,
    pub steam_appid: u32,
    pub steam_buildid: Option<String>,
    pub source_kind: PatchSourceKind,
    pub installed_at: DateTime<Utc>,
    pub files: Vec<TrackedFile>,
    #[serde(default)]
    pub dll_overrides: Vec<String>,
    #[serde(default)]
    pub launch_options_hint: Option<String>,
    /// Original download descriptor so PatchVault can check for updates & re-apply across all methods.
    #[serde(default)]
    pub download: Option<PatchDownload>,
    /// Original install rules preserved for updates/re-apply.
    #[serde(default)]
    pub install_rules: InstallRules,
    /// SHA-256 of the source archive/file installed (used for update detection across feeds/local/URLs).
    #[serde(default)]
    pub payload_sha256: Option<String>,
    /// HTTP ETag captured at download time (used for direct URL HEAD update checks).
    #[serde(default)]
    pub http_etag: Option<String>,
    /// HTTP Last-Modified captured at download time (used for direct URL HEAD update checks).
    #[serde(default)]
    pub http_last_modified: Option<String>,
    /// HTTP Content-Length captured at download time.
    #[serde(default)]
    pub http_content_length: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchUpdateInfo {
    pub appid: u32,
    pub game_name: String,
    pub patch_id: String,
    pub patch_name: String,
    pub source_kind: PatchSourceKind,
    pub installed_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub reason: String,
    #[serde(default)]
    pub updated_patch: Option<PatchEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchUpdateItem {
    pub appid: u32,
    pub patch_id: String,
    pub ok: bool,
    #[serde(default)]
    pub new_version: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatchIntegrityState {
    Healthy,
    SteamUpdated,
    FilesModified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledPatchStatus {
    #[serde(default)]
    pub installer_verified: bool,
    pub receipt: InstallReceipt,
    pub state: PatchIntegrityState,
    pub modified_files: Vec<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub latest_version: Option<String>,
}

/// An owned, installed Steam game discovered from `libraryfolders.vdf` + `appmanifest_*.acf`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteamGame {
    pub appid: u32,
    pub name: String,
    pub install_dir: String,
    pub install_path: String,
    pub library_path: String,
    pub buildid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlsite_id: Option<String>,
    pub size_on_disk: u64,
    #[serde(default)]
    pub installed_patches: Vec<InstalledPatchStatus>,
    #[serde(default)]
    pub available_patches: Vec<PatchEntry>,
}

/// VNDB release metadata returned for a Steam AppID lookup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VndbPatchHint {
    pub steam_appid: u32,
    pub vn_id: String,
    pub vn_title: String,
    pub steam_release_censored: bool,
    pub adult_releases: Vec<VndbReleaseInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VndbReleaseInfo {
    pub id: String,
    pub title: String,
    pub is_patch: bool,
    #[serde(default)]
    pub official: bool,
    #[serde(default)]
    pub is_fan_translation: bool,
    #[serde(default)]
    pub languages: Vec<String>,
    pub freeware: bool,
    pub minage: Option<u32>,
    pub has_ero: bool,
    pub uncensored: Option<bool>,
    pub producers: Vec<String>,
    pub official_url: Option<String>,
}

/// A patch, append disk, or English translation file discovered on Internet Archive (archive.org).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveOrgPatchFile {
    #[serde(default)]
    pub checksum_path: Option<String>,
    pub item_id: String,
    pub item_title: String,
    pub file_path: String,
    pub file_name: String,
    pub download_url: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    pub category: PatchCategory,
    /// Suggested install order step (1=base update, 2=append 1, 3=append 2, 4=append 2.0+, 5=18+ restoration, 6=English TL last).
    pub install_order: u8,
    #[serde(default)]
    pub is_exe_installer: bool,
    #[serde(default)]
    pub locale_hint: Option<String>,
}

/// Result of searching archive.org for game patches, append disks, and fan translations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveOrgSearchResult {
    pub query: String,
    pub items_checked: usize,
    pub patches: Vec<ArchiveOrgPatchFile>,
}

/// Unified cached catalog stored locally on disk.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CachedCatalog {
    pub refreshed_at: Option<DateTime<Utc>>,
    pub patches: Vec<PatchEntry>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Core status summary returned to plugins.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreStatus {
    pub version: String,
    pub steam_root: Option<String>,
    pub data_dir: String,
    pub owned_games_count: usize,
    pub catalog_patches_count: usize,
    pub installed_patches_count: usize,
    pub signed_in_accounts: Vec<AccountSummary>,
    pub catalog_refreshed_at: Option<DateTime<Utc>>,
}

export type PatchCategory =
  | "adult_18"
  | "english_translation"
  | "adult_and_english_tl"
  | "append_disk"
  | "restoration"
  | "mod";

export type PatchSourceKind =
  | "catalog_feed"
  | "github_repo"
  | "jast_usa"
  | "kagura_games"
  | "shiravune"
  | "nekonyan"
  | "denpasoft"
  | "manga_gamer"
  | "archive_org"
  | "local_archive"
  | "direct_url";

export type AccountProvider =
  | "jast_usa"
  | "johren"
  | "denpasoft"
  | "manga_gamer"
  | "github"
  | "custom";

export interface AccountSummary {
  provider: AccountProvider;
  display_name: string;
  label: string;
  email: string | null;
  signed_in: boolean;
  auth_kind: string;
  domains: string[];
  updated_at: string;
}

export interface InstallRules {
  python_installer?: string | null;
  installed_sha256?: Record<string,string>;
  archive_subpath?: string | null;
  strip_components?: number | null;
  target_subdir?: string | null;
  delete_files?: string[];
  dll_overrides?: string[];
  launch_options_hint?: string | null;
}

export type PatchDownload =
  | {
      kind: "direct_url";
      url: string;
      filename?: string | null;
      requires_account?: AccountProvider | null;
    }
  | {
      kind: "github_release";
      owner: string;
      repo: string;
      tag?: string | null;
      asset_name?: string | null;
      download_url?: string | null;
    }
  | {
      kind: "jast_link";
      game_id: number;
      game_link_id: number;
      product_name?: string | null;
      label?: string | null;
    }
  | {
      kind: "local_path";
      path: string;
    }
  | {
      kind: "external_portal";
      page_url: string;
      instructions?: string | null;
      requires_account?: AccountProvider | null;
    };

export interface PatchEntry {
  id: string;
  steam_appid: number | null;
  game_title: string;
  patch_name: string;
  version: string;
  publisher: string;
  source_kind: PatchSourceKind;
  source_label: string;
  category?: PatchCategory | null;
  description: string;
  homepage: string | null;
  sha256: string | null;
  size_bytes: number | null;
  tags: string[];
  download: PatchDownload;
  install_rules: InstallRules;
}

export interface TrackedFile {
  relative_path: string;
  overwritten: boolean;
  deleted: boolean;
  installed_sha256: string | null;
  original_sha256: string | null;
}

export interface InstallReceipt {
  installer?: string | null;
  detected?: boolean;
  patch_id: string;
  patch_name: string;
  version: string;
  steam_appid: number;
  steam_buildid: string | null;
  source_kind: PatchSourceKind;
  installed_at: string;
  files: TrackedFile[];
  dll_overrides: string[];
  launch_options_hint: string | null;
  download?: PatchDownload | null;
  install_rules?: InstallRules;
  payload_sha256?: string | null;
  http_etag?: string | null;
  http_last_modified?: string | null;
  http_content_length?: number | null;
}

export interface PatchUpdateInfo {
  appid: number;
  game_name: string;
  patch_id: string;
  patch_name: string;
  source_kind: PatchSourceKind;
  installed_version: string;
  latest_version: string;
  update_available: boolean;
  reason: string;
  updated_patch?: PatchEntry | null;
}

export interface BatchUpdateItem {
  appid: number;
  patch_id: string;
  ok: boolean;
  new_version?: string | null;
  error?: string | null;
}

export type PatchIntegrityState = "healthy" | "steam_updated" | "files_modified";

export interface InstalledPatchStatus {
  installer_verified?: boolean;
  receipt: InstallReceipt;
  state: PatchIntegrityState;
  modified_files: string[];
  update_available: boolean;
  latest_version: string | null;
}

export interface SteamGame {
  appid: number;
  name: string;
  install_dir: string;
  install_path: string;
  library_path: string;
  buildid: string | null;
  size_on_disk: number;
  installed_patches: InstalledPatchStatus[];
  available_patches: PatchEntry[];
}

export interface LibraryScanResult {
  games: SteamGame[];
  unbound_patches: PatchEntry[];
}

export interface FeedSubscription {
  name: string;
  url: string;
  enabled: boolean;
}

export interface GithubUserSource {
  username: string;
  topic?: string | null;
  enabled: boolean;
}

export interface GithubRepoSource {
  owner: string;
  repo: string;
  steam_appid_override?: number | null;
  enabled: boolean;
}

export interface PatchVaultConfig {
  steam_root_override: string | null;
  feeds: FeedSubscription[];
  github_users: GithubUserSource[];
  github_repos: GithubRepoSource[];
  vndb_lookup_enabled: boolean;
  delete_verified_installers?: boolean;
  jast_appid_map: Record<string, number>;
}

export interface CachedCatalog {
  refreshed_at: string | null;
  patches: PatchEntry[];
  warnings: string[];
}

export interface VndbReleaseInfo {
  id: string;
  title: string;
  is_patch: boolean;
  official?: boolean;
  is_fan_translation?: boolean;
  languages?: string[];
  freeware: boolean;
  minage: number | null;
  has_ero: boolean;
  uncensored: boolean | null;
  producers: string[];
  official_url: string | null;
}

export interface VndbPatchHint {
  steam_appid: number;
  vn_id: string;
  vn_title: string;
  steam_release_censored: boolean;
  adult_releases: VndbReleaseInfo[];
}

export interface ArchiveOrgPatchFile {
  item_id: string;
  item_title: string;
  file_path: string;
  file_name: string;
  download_url: string;
  size_bytes: number | null;
  category: PatchCategory;
  install_order: number;
  is_exe_installer: boolean;
  locale_hint: string | null;
}

export interface ArchiveOrgSearchResult {
  query: string;
  items_checked: number;
  patches: ArchiveOrgPatchFile[];
}

export interface BrowserDownload {
  name: string;
  path: string;
  size: number;
  changed: number;
}

export interface Discovery {
  kagura_release?: { name: string; size: number; requires_dlc: boolean };
  kagura_downloads?: BrowserDownload[];
  parent?: { name: string; appid: string } | null;
  portals?: { publisher: string; url: string; instructions?: boolean }[];
  local_conflict?: boolean;
  repairs?: Record<string, string[]>;
  detected?: boolean;
  appid: number;
  title: string;
  checked_at: string;
  patches: PatchEntry[];
  review: ArchiveOrgPatchFile[];
  vndb: VndbPatchHint | null;
  warnings: string[];
}

export interface CoreStatus {
  version: string;
  steam_root: string | null;
  data_dir: string;
  owned_games_count: number;
  catalog_patches_count: number;
  installed_patches_count: number;
  signed_in_accounts: AccountSummary[];
  catalog_refreshed_at: string | null;
}

export interface RpcEnvelope<T> {
  ok: boolean;
  result?: T;
  error?: string;
}

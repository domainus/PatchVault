import type {
  AccountProvider,
  AccountSummary,
  ArchiveOrgSearchResult,
  BatchUpdateItem,
  BrowserDownload,
  CachedCatalog,
  CoreStatus,
  Discovery,
  InstallReceipt,
  LibraryScanResult,
  PatchEntry,
  PatchUpdateInfo,
  PatchVaultConfig,
  VndbPatchHint,
} from "./types";

/**
 * Platform-agnostic RPC bridge implemented by both:
 * - Decky Loader (`@decky/api` `callable` -> Python `main.py` -> `patchvault-core`)
 * - Millennium v3 (`backend.*` FFI -> Lua `rpc_functions.lua` -> `patchvault-core`)
 */
export interface PatchVaultBridge {
  missingDependencies?(): Promise<string[]>;
  installDependencies?(): Promise<void>;
  setupLicense?(appid: number, session: string, answer: string): Promise<{session: string; text: string} | null>;
  verifyKagura?(appid: number): Promise<InstallReceipt>;
  installKagura?(appid: number): Promise<InstallReceipt>;
  openPublisher?(url: string): Promise<boolean>;
  recentDownloads(since: number): Promise<BrowserDownload[]>;
  getStatus(): Promise<CoreStatus>;
  discoverPatches(appid: number, refresh?: boolean): Promise<Discovery>;
  scanLibrary(): Promise<LibraryScanResult>;
  refreshCatalog(): Promise<CachedCatalog>;
  installPatch(appid: number, patchId: string): Promise<InstallReceipt>;
  installUrl(appid: number, url: string): Promise<InstallReceipt>;
  installLocal(appid: number, path: string, name?: string): Promise<InstallReceipt>;
  launchInstaller(appid: number, patchId: string, manual?: boolean): Promise<boolean>;
  deleteInstaller(appid: number, patchId: string): Promise<boolean>;
  uninstallPatch(appid: number, patchId: string): Promise<InstallReceipt>;
  checkUpdates(appid?: number, refresh?: boolean): Promise<PatchUpdateInfo[]>;
  updatePatch(appid: number, patchId: string): Promise<InstallReceipt>;
  updateAllPatches(): Promise<BatchUpdateItem[]>;
  resolveUrl(url: string, appid?: number): Promise<PatchEntry>;
  lookupVndb(appid?: number, title?: string): Promise<VndbPatchHint | null>;
  searchArchiveOrg(query: string, maxItems?: number): Promise<ArchiveOrgSearchResult>;
  getSources(): Promise<PatchVaultConfig>;
  updateSources(config: PatchVaultConfig): Promise<PatchVaultConfig>;
  addFeed(name: string, url: string): Promise<PatchVaultConfig>;
  addGithubUser(username: string, topic?: string): Promise<PatchVaultConfig>;
  addGithubRepo(owner: string, repo: string, steamAppid?: number): Promise<PatchVaultConfig>;
  listAccounts(): Promise<AccountSummary[]>;
  loginJast(email: string, password: string): Promise<AccountSummary>;
  saveSession(params: {
    provider: AccountProvider;
    label?: string;
    email?: string;
    bearer_token?: string;
    cookie_header?: string;
    domains?: string[];
  }): Promise<AccountSummary>;
  logoutAccount(provider: AccountProvider, label?: string): Promise<{ removed: boolean }>;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (!bytes || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unitIdx = 0;
  while (value >= 1024 && unitIdx < units.length - 1) {
    value /= 1024;
    unitIdx += 1;
  }
  return `${value.toFixed(unitIdx === 0 ? 0 : 1)} ${units[unitIdx]}`;
}

export function sourceKindLabel(kind: PatchEntry["source_kind"]): string {
  switch (kind) {
    case "github_repo":
      return "GitHub";
    case "jast_usa":
      return "JAST USA";
    case "kagura_games":
      return "Kagura Games";
    case "shiravune":
      return "Shiravune / Johren";
    case "nekonyan":
      return "NekoNyan";
    case "denpasoft":
      return "Denpasoft";
    case "manga_gamer":
      return "MangaGamer";
    case "archive_org":
      return "Archive.org";
    case "catalog_feed":
      return "Catalog Feed";
    case "local_archive":
      return "Local Archive";
    case "direct_url":
      return "Direct URL";
  }
}

export function patchCategoryLabel(patch: Pick<PatchEntry, "category" | "tags">): string {
  switch (patch.category) {
    case "adult_18":
      return "18+ Patch";
    case "english_translation":
      return "English Fan TL";
    case "adult_and_english_tl":
      return "18+ & English Fan TL";
    case "append_disk":
      return "Append Disk";
    case "restoration":
      return "Restoration Patch";
    case "mod":
      return "Fan Mod / Fix";
  }
  const tags = (patch.tags ?? []).map((t) => t.toLowerCase());
  const isTl = tags.some((t) =>
    ["english", "translation", "fan-tl", "fan-translation", "tl", "en"].includes(t)
  );
  const is18 = tags.some((t) => ["18+", "adult", "r18", "uncensor", "restoration"].includes(t));
  if (isTl && is18) return "18+ & English Fan TL";
  if (isTl) return "English Fan TL";
  if (is18) return "18+ Patch";
  return "";
}

export function integrityBadgeText(state: "healthy" | "steam_updated" | "files_modified"): string {
  switch (state) {
    case "healthy":
      return "Installed";
    case "steam_updated":
      return "Steam updated — verify/re-apply";
    case "files_modified":
      return "Files overwritten — re-apply";
  }
}

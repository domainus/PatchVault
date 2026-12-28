import { callable } from "@decky/api";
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
} from "../../../packages/shared/src/types";
import type { PatchVaultBridge } from "../../../packages/shared/src/bridge";

const rpcLicense = callable<[number, string, string], {session: string; text: string} | null>("setup_license");
const rpcKagura = callable<[appid: number, use_browser: boolean], InstallReceipt>("install_kagura");
const rpcPublisher = callable<[url: string], boolean>("open_publisher");
const rpcDownloads = callable<[since: number], BrowserDownload[]>("recent_downloads");
const rpcStatus = callable<[], CoreStatus>("get_status");
const rpcDiscover = callable<[appid: number, refresh: boolean], Discovery>("discover_patches");
const rpcScanLibrary = callable<[], LibraryScanResult>("scan_library");
const rpcRefreshCatalog = callable<[], CachedCatalog>("refresh_catalog");
const rpcInstallPatch = callable<[appid: number, patch_id: string], InstallReceipt>("install_patch");
const rpcInstallUrl = callable<[appid: number, url: string], InstallReceipt>("install_url");
const rpcInstallLocal = callable<
  [appid: number, path: string, name?: string],
  InstallReceipt
>("install_local");
const rpcLaunchInstaller = callable<[appid: number, patch_id: string, manual: boolean], boolean>("launch_installer");
const rpcUninstallPatch = callable<[appid: number, patch_id: string], InstallReceipt>(
  "uninstall_patch"
);
const rpcCheckUpdates = callable<[appid?: number, refresh?: boolean], PatchUpdateInfo[]>(
  "check_updates"
);
const rpcUpdatePatch = callable<[appid: number, patch_id: string], InstallReceipt>("update_patch");
const rpcUpdateAllPatches = callable<[], BatchUpdateItem[]>("update_all_patches");
const rpcResolveUrl = callable<[url: string, appid?: number], PatchEntry>("resolve_url");
const rpcLookupVndb = callable<[appid?: number, title?: string], VndbPatchHint | null>("lookup_vndb");
const rpcSearchArchiveOrg = callable<[query: string, max_items?: number], ArchiveOrgSearchResult>(
  "search_archive_org"
);
const rpcGetSources = callable<[], PatchVaultConfig>("get_sources");
const rpcUpdateSources = callable<[config: PatchVaultConfig], PatchVaultConfig>("update_sources");
const rpcAddFeed = callable<[name: string, url: string], PatchVaultConfig>("add_feed");
const rpcAddGithubUser = callable<[username: string, topic?: string], PatchVaultConfig>(
  "add_github_user"
);
const rpcAddGithubRepo = callable<
  [owner: string, repo: string, steam_appid?: number],
  PatchVaultConfig
>("add_github_repo");
const rpcListAccounts = callable<[], AccountSummary[]>("list_accounts");
const rpcLoginJast = callable<[email: string, password: string], AccountSummary>("login_jast");
const rpcSaveSession = callable<[params: Record<string, unknown>], AccountSummary>("save_session");
const rpcLogoutAccount = callable<
  [provider: AccountProvider, label?: string],
  { removed: boolean }
>("logout_account");

export const deckyBridge: PatchVaultBridge = {
  missingDependencies: callable<[], string[]>("missing_dependencies"),
  installDependencies: callable<[], void>("install_dependencies"),
  setupLicense: (appid, session, answer) => rpcLicense(appid, session, answer),
  installKagura: (appid) => rpcKagura(appid, false),
  verifyKagura: (appid) => rpcKagura(appid, true),
  openPublisher: (url) => rpcPublisher(url),
  recentDownloads: (since) => rpcDownloads(since),
  getStatus: () => rpcStatus(),
  discoverPatches: (appid, refresh = false) => rpcDiscover(appid, refresh),
  scanLibrary: () => rpcScanLibrary(),
  refreshCatalog: () => rpcRefreshCatalog(),
  installPatch: (appid, patchId) => rpcInstallPatch(appid, patchId),
  installUrl: (appid, url) => rpcInstallUrl(appid, url),
  installLocal: (appid, path, name) => rpcInstallLocal(appid, path, name),
  launchInstaller: (appid, patchId, manual = false) => rpcLaunchInstaller(appid, patchId, manual),
  deleteInstaller: callable<[number, string], boolean>("delete_installer"),
  uninstallPatch: (appid, patchId) => rpcUninstallPatch(appid, patchId),
  checkUpdates: (appid, refresh = true) => rpcCheckUpdates(appid, refresh),
  updatePatch: (appid, patchId) => rpcUpdatePatch(appid, patchId),
  updateAllPatches: () => rpcUpdateAllPatches(),
  resolveUrl: (url, appid) => rpcResolveUrl(url, appid),
  lookupVndb: (appid, title) => rpcLookupVndb(appid, title),
  searchArchiveOrg: (query, maxItems) => rpcSearchArchiveOrg(query, maxItems),
  getSources: () => rpcGetSources(),
  updateSources: (config) => rpcUpdateSources(config),
  addFeed: (name, url) => rpcAddFeed(name, url),
  addGithubUser: (username, topic) => rpcAddGithubUser(username, topic),
  addGithubRepo: (owner, repo, steamAppid) => rpcAddGithubRepo(owner, repo, steamAppid),
  listAccounts: () => rpcListAccounts(),
  loginJast: (email, password) => rpcLoginJast(email, password),
  saveSession: (params) => rpcSaveSession(params),
  logoutAccount: (provider, label) => rpcLogoutAccount(provider, label),
};

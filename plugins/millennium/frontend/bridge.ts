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
  PatchVaultBridge,
  PatchVaultConfig,
  RpcEnvelope,
  VndbPatchHint,
} from "../../../packages/shared/src/index";

async function invokeCore<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  const raw: unknown = await backend.pvRpc(method, JSON.stringify(params));
  const envelope = (typeof raw === "string" ? JSON.parse(raw) : raw) as RpcEnvelope<T>;
  if (!envelope || typeof envelope !== "object" || !envelope.ok) {
    throw new Error((envelope as RpcEnvelope<T>)?.error || `PatchVault RPC failed: ${method}`);
  }
  return envelope.result as T;
}

export const millenniumBridge: PatchVaultBridge = {
  recentDownloads: (since) => invokeCore<BrowserDownload[]>("recent_downloads", { since }),
  getStatus: () => invokeCore<CoreStatus>("status"),
  discoverPatches: (appid, refresh = false) => invokeCore<Discovery>("discover_patches", { appid, refresh }),
  scanLibrary: () => invokeCore<LibraryScanResult>("scan_library"),
  refreshCatalog: () => invokeCore<CachedCatalog>("refresh_catalog"),
  installPatch: (appid, patchId) =>
    invokeCore<InstallReceipt>("install_patch", { appid, patch_id: patchId }),
  installKagura: async (appid) => {
    const receipt = await invokeCore<InstallReceipt | null>("install_verified_kagura", { appid });
    if (!receipt) throw Error("No exact English installer found. Open the Kagura page and import the download.");
    return receipt;
  },
  installUrl: (appid, url) => invokeCore<InstallReceipt>("install_url", { appid, url }),
  installLocal: (appid, path, name) =>
    invokeCore<InstallReceipt>("install_local", { appid, path, name }),
  launchInstaller: (appid, patchId, manual = false) => invokeCore<boolean>("launch_installer", { appid, patch_id: patchId, manual }),
  deleteInstaller: (appid, patchId) => invokeCore<boolean>("delete_installer", { appid, patch_id: patchId }),
  uninstallPatch: (appid, patchId) =>
    invokeCore<InstallReceipt>("uninstall_patch", { appid, patch_id: patchId }),
  checkUpdates: (appid, refresh = true) =>
    invokeCore<PatchUpdateInfo[]>("check_updates", { appid, refresh }),
  updatePatch: (appid, patchId) =>
    invokeCore<InstallReceipt>("update_patch", { appid, patch_id: patchId }),
  updateAllPatches: () => invokeCore<BatchUpdateItem[]>("update_all_patches"),
  resolveUrl: (url, appid) => invokeCore<PatchEntry>("resolve_url", { url, appid }),
  lookupVndb: (appid, title) =>
    invokeCore<VndbPatchHint | null>("lookup_vndb", { appid, title }),
  searchArchiveOrg: (query, maxItems = 5) =>
    invokeCore<ArchiveOrgSearchResult>("search_archive_org", { query, max_items: maxItems }),
  getSources: () => invokeCore<PatchVaultConfig>("sources_get"),
  updateSources: (config) =>
    invokeCore<PatchVaultConfig>("sources_update", config as unknown as Record<string, unknown>),
  addFeed: (name, url) => invokeCore<PatchVaultConfig>("add_feed", { name, url }),
  addGithubUser: (username, topic) =>
    invokeCore<PatchVaultConfig>("add_github_user", { username, topic }),
  addGithubRepo: (owner, repo, steamAppid) =>
    invokeCore<PatchVaultConfig>("add_github_repo", {
      owner,
      repo,
      steam_appid: steamAppid,
    }),
  listAccounts: () => invokeCore<AccountSummary[]>("accounts_list"),
  loginJast: (email, password) =>
    invokeCore<AccountSummary>("account_login_jast", { email, password }),
  saveSession: (params) =>
    invokeCore<AccountSummary>("account_save_session", params as unknown as Record<string, unknown>),
  logoutAccount: (provider: AccountProvider, label?: string) =>
    invokeCore<{ removed: boolean }>("account_logout", { provider, label }),
};

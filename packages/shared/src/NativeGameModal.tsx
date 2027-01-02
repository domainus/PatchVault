import React, { useCallback, useEffect, useState } from "react";
import { formatBytes, integrityBadgeText, patchCategoryLabel, sourceKindLabel } from "./bridge";
import { useDependencies } from "./useDependencies";
import type { PatchVaultController } from "./controller";
import type { SteamNativeKit } from "./steamContextMenu";
import type {
  ArchiveOrgSearchResult,
  BrowserDownload,
  Discovery,
  PatchEntry,
  PatchUpdateInfo,
  SteamGame,
  VndbPatchHint,
} from "./types";

function errText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

const layout = `
.pv-game { overflow-wrap:anywhere; line-height:1.45; min-width:0; color:var(--se-text,inherit); font-family:var(--se-font,inherit); }
.pv-game .pv-result > div { max-width:100%; }
.pv-game .pv-result button, .pv-game .pv-actions button, .pv-game .pv-foot button {
  max-width:100%; white-space:normal; height:auto; min-height:36px; line-height:1.3; padding-block:8px;
}
.pv-game .pv-tabs button > span { max-width:100%; justify-content:center; }
.pv-game .pv-tabs button svg { flex:none; }
.pv-game .pv-files { margin:8px 0; padding-inline-start:20px; font-size:var(--se-fs-base,14px); }
.pv-game [role="alert"] { color:var(--se-text-strong,inherit); }
.pv-game .pv-scroll { scrollbar-gutter:stable; }

.pv-game progress { display:block; width:100%; height:6px; margin:10px 0 18px; accent-color:var(--se-accent,var(--gpColor-Blue, #1a9fff)); }
.pv-game .pv-scroll { max-height:min(54vh,440px); overflow-y:auto; padding:5px 6px; }
.pv-game .pv-tabs { display:grid; grid-template-columns:repeat(3,minmax(0,1fr)); gap:5px; margin-bottom:16px; }
.pv-game .pv-tabs button, .pv-game .pv-actions button { min-width:0; width:auto; padding-inline:14px; min-height:36px; }
.pv-game .pv-tabs button { padding-inline:4px; }
.pv-game .pv-row { padding:10px 0 16px; }
.pv-game .pv-result { display:flex; align-items:center; gap:12px; flex-wrap:wrap; }
.pv-game .pv-result > button { width:auto; min-width:100px; padding-inline:14px; flex-shrink:0; }
.pv-game .pv-row + .pv-row { border-top:1px solid color-mix(in srgb,currentColor 15%,transparent); }
.pv-game .pv-title { font-size:var(--se-fs-lg,18px); color:var(--se-text-strong,inherit); font-weight:600; line-height:1.3; margin-bottom:5px; }
.pv-game .pv-note { font-size:var(--se-fs-base,14px); color:var(--se-text-muted,inherit); margin-top:5px; }
.pv-game .pv-actions { display:flex; flex-wrap:wrap; gap:8px; margin-top:14px; }
.pv-game .pv-status { display:flex; gap:7px; align-items:center; font-weight:600; margin-bottom:8px; }
.pv-game .pv-rule { margin:12px 0; height:1px; background:currentColor; opacity:.15; }
.pv-game .pv-foot { display:flex; justify-content:space-between; align-items:center; flex-wrap:wrap; gap:8px; }
.pv-game .pv-foot button { width:auto; min-width:96px; padding-inline:14px; }
.pv-game button:focus-visible { outline:2px solid var(--se-accent,currentColor); outline-offset:2px; }
/* Leave room for Gaming Mode's persistent header and controller legend. */
.GamepadMode .pv-game .pv-scroll { height:clamp(155px,calc(100vh - 312px),300px); }
.GamepadMode .pv-game .pv-tabs { margin-bottom:6px; }
.GamepadMode .pv-game .pv-rule { margin:6px 0; }
.GamepadMode .pv-game .pv-row { padding:5px 0 8px; }
.GamepadMode .pv-game .pv-status, .GamepadMode .pv-game .pv-title { margin-bottom:2px; }
.GamepadMode .pv-game .pv-actions { margin-top:7px; }
.GamepadMode .pv-game .pv-note { margin-top:2px; }
.GamepadMode .pv-game .pv-result { gap:6px; }
@media (prefers-reduced-motion:no-preference) {
 .pv-game button { transition:scale 120ms ease-out; }
 .pv-game button:active:not(:disabled) { scale:.96; }
}
`;

function PatchRow({
  label,
  description,
  children,
  childrenLayout,
}: {
  label: string;
  description: string;
  children?: React.ReactNode;
  childrenLayout?: "inline" | "below";
}) {
  return (
    <section
      className="pv-row pv-result"
      style={{ flexDirection: childrenLayout === "below" ? "column" : "row" }}
    >
      <div style={{ flex: "1 1 60%", minWidth: 0 }}>
        <div style={{ fontWeight: 600 }}>{label}</div>
        <div className="pv-note">{description}</div>
      </div>
      {children}
    </section>
  );
}

const tools = {
  Patches: "m3 7 9-4 9 4-9 4-9-4Zm0 5 9 4 9-4M3 17l9 4 9-4",
  Import: "M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5",
  Search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6",
};
type Page = keyof typeof tools;

export const GamePatchModal: React.FC<{
  appid: number;
  controller: PatchVaultController;
  kit: SteamNativeKit;
  closeModal?: () => void;
}> = ({ appid, controller, kit, closeModal }) => {
  const {
    ModalRoot,
    DialogHeader,
    DialogBody,
    DialogBodyText,
    DialogControlsSection,
    DialogControlsSectionHeader,
    DialogButton,
    DialogButtonPrimary,
    TextField,
    Focusable,
  } = kit;

  const [game, setGame] = useState<SteamGame | undefined>(() => controller.getCachedGame(appid));
  const [unbound, setUnbound] = useState<PatchEntry[]>([]);
  const missing = useDependencies(controller);
  const dependencies = missing?.names === "Firefox" ? null : missing;
  const [busy, setBusy] = useState<string | null>(null);
  const [license, setLicense] = useState<{session: string; text: string} | null>(null);
  useEffect(() => {
    const check = controller.bridge.setupLicense;
    if (!check || license || !busy?.toLowerCase().includes("install")) return;
    let active = true;
    const timer = setInterval(async () => {
      const prompt = await check(appid, "", "").catch(() => null);
      if (active && prompt) {
        setLicense(prompt);
        scroll.current?.scrollTo(0, 0);
      }
    }, 1000);
    return () => { active = false; clearInterval(timer); };
  }, [appid, controller, license, busy]);
  const answerLicense = async (answer: string) => {
    if (license) await controller.bridge.setupLicense?.(appid, license.session, answer);
    setLicense(null);
  };
  const [liveUpdates, setLiveUpdates] = useState<Record<string, PatchUpdateInfo>>({});
  const [vndb, setVndb] = useState<VndbPatchHint | null>(null);
  const [discovery, setDiscovery] = useState<Discovery | null>(null);
  const [searching, setSearching] = useState(true);
  const [discoveryError, setDiscoveryError] = useState("");
  const [page, setPage] = useState<Page>("Patches");
  const [loading, setLoading] = useState(!game);
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState("");
  const scroll = React.useRef<HTMLDivElement>(null);
  const changePage = (next: Page) => {
    setConfirm("");
    setError("");
    setPage(next);
    scroll.current?.scrollTo(0, 0);
  };
  const [archiveRes, setArchiveRes] = useState<ArchiveOrgSearchResult | null>(null);
  const [archiveQuery, setArchiveQuery] = useState<string>(() => game?.name ?? "");
  const [urlInput, setUrlInput] = useState<string>("");
  const [localInput, setLocalInput] = useState<string>("");

  const [since, setSince] = useState<number | null>(null);
  const [downloads, setDownloads] = useState<BrowserDownload[]>([]);
  const [scanNumber, setScanNumber] = useState(0);
  const [downloadNote, setDownloadNote] = useState("");

  const openPublisher = async (link: string, instructions = false) => {
    setBusy("Opening browser…");
    const started = Date.now();
    try {
      const url = new URL(link.trim());
      if (url.protocol !== "https:" || url.username || url.password) throw Error("Use an HTTPS publisher link.");
      const client = (globalThis as typeof globalThis & {
        SteamClient?: { URL?: { ExecuteSteamURL?: (uri: string) => void } };
      }).SteamClient;
      if (!(await controller.bridge.openPublisher?.(url.href))) {
        if (client?.URL?.ExecuteSteamURL) client.URL.ExecuteSteamURL(`steam://openurl_external/${url.href}`);
        else window.open(url.href, "_blank", "noopener,noreferrer");
      }
      if (instructions) return;
      setDownloads([]);
      setDownloadNote("Complete the browser check and save the patch to Downloads.");
      setSince(started);
      changePage("Import");
    } catch (err) {
      setError(errText(err));
    } finally {
      setBusy(null);
    }
  };

  useEffect(() => {
    if (page !== "Import" || since === null) return;
    let active = true;
    let pending = false;
    const check = async () => {
      if (!active || pending) return;
      pending = true;
      try {
        const files = await controller.bridge.recentDownloads(since);
        if (active) {
          setDownloads(files);
          setDownloadNote(files.length ? "" : since ? "Save the patch to Downloads in your browser. Waiting for the file…" : "No recent archives or installers.");
        }
      } catch {
        if (active) setDownloadNote("Could not read Downloads. Enter the file path below.");
      } finally {
        pending = false;
      }
    };
    void check();
    window.addEventListener("focus", check);
    const timer = window.setInterval(() => {
      if (since && Date.now() - since < 600000) void check();
      else window.clearInterval(timer);
    }, 3500);
    return () => {
      active = false;
      window.removeEventListener("focus", check);
      window.clearInterval(timer);
    };
  }, [controller, page, since, scanNumber]);

  const reload = useCallback(async () => {
    try {
      const lib = await controller.refreshCache();
      const foundGame = lib.games.find((g) => g.appid === appid);
      setGame(foundGame);
      if (foundGame) setArchiveQuery((q) => q || foundGame.name);
      setUnbound(lib.unbound_patches);
    } catch (err) {
      setError(errText(err));
    } finally {
      setLoading(false);
    }
  }, [appid, controller]);

  useEffect(() => {
    reload();
  }, [reload]);

  const run = async (label: string, fn: () => Promise<void>, rescan = true) => {
    setError("");
    scroll.current?.scrollTo(0, 0);
    setBusy(label);
    setConfirm("");
    try {
      await fn();
      if (rescan) await reload();
    } catch (err) {
      setError(errText(err));
    } finally {
      setLicense(null);
      setBusy(null);
    }
  };

  const installKagura = (browser = false) =>
    run(browser ? "Waiting for publisher verification…" : "Checking Kagura and downloading the patch…", async () => {
      const bridge = controller.bridge;
      const receipt = browser ? await bridge.verifyKagura!(appid) : await bridge.installKagura!(appid);
      if (receipt.installer) {
        setBusy("Installing the patch…");
        try {
          await bridge.launchInstaller(appid, receipt.patch_id);
        } finally {
          await reload();
        }
      }
    });

  const importLocal = (path: string, selected?: BrowserDownload) =>
    run("Importing patch…", async () => {
      if (selected) {
        const current = await controller.bridge.recentDownloads(since ?? 0);
        if (!current.some((f) => f.path === path && f.size === selected.size && f.changed === selected.changed))
          throw Error("The download changed. Review the file again.");
      }
      const r = await controller.bridge.installLocal(appid, path);
      controller.notify(r.installer ? "Installer ready" : r.detected ? "Existing patch detected" : "Patch Installed",
        `${r.patch_name} (${r.files.length} files)`);
      setLocalInput("");
      setSince(null);
      setDownloads([]);
      changePage("Patches");
    });

  const discover = useCallback(
    async (refresh = false) => {
      setSearching(true);
      setDiscoveryError("");
      try {
        if (refresh) {
          try {
            const catalog = await controller.bridge.refreshCatalog();
            await reload();
            if (catalog.warnings.length) setDiscoveryError(catalog.warnings.join(" · "));
          } catch (err) {
            setDiscoveryError(errText(err));
          }
        }
        const result = await controller.discover(appid, refresh);
        if (result.detected) await reload();
        setDiscovery(result);
        setVndb(result.vndb ?? null);
      } catch (error) {
        setDiscoveryError(errText(error));
      } finally {
        setSearching(false);
      }
    },
    [appid, controller, reload]
  );

  useEffect(() => {
    if (game?.appid === appid) void discover();
  }, [game?.appid, appid, discover]);

  const installed = game?.installed_patches ?? [];
  const tracking = installed.some((i) => i.receipt.detected || i.receipt.installer || i.receipt.download?.kind === "github_release");
  useEffect(() => {
    if (!tracking) return;
    let active = true;
    controller.bridge
      .checkUpdates(appid, false)
      .then((checks) => {
        if (!active) return;
        setLiveUpdates(Object.fromEntries(checks.map((c) => [c.patch_id, c])));
        if (checks.some(c => installed.some(i => i.receipt.patch_id === c.patch_id && i.receipt.version !== c.installed_version))) {
          void reload();
        }
      })
      .catch((err) => {
        if (active) controller.notify("Could not check for updates", errText(err));
      });
    return () => {
      active = false;
    };
  }, [appid, controller, tracking]);
  const conflict = discovery?.local_conflict;
  const catalog = game?.available_patches ?? [];
  const portals = discovery?.portals ?? [];
  const kagura = discovery?.kagura_release;
  const parent = discovery?.parent;
  const available =
    searching
      ? []
      : [
          ...catalog,
          ...(discovery?.patches ?? []).filter(
            (p) => !catalog.some((c) => c.id === p.id || (c.sha256 && c.sha256 === p.sha256))
          ),
        ].filter(
          (p) =>
            (!conflict || discovery?.repairs?.[p.id]) &&
            !installed.some(
              (i) => i.receipt.patch_id === p.id || (p.sha256 && p.sha256 === i.receipt.payload_sha256)
            )
        );

  return (
    <ModalRoot closeModal={closeModal} onCancel={closeModal}>
      <DialogHeader>{game?.name ?? "Game patches"}</DialogHeader>
      <DialogBody>
        <div className="pv-game">
          <style>{layout}</style>
          <Focusable className="pv-tabs" flow-children="horizontal" role="group" aria-label="Patch tools">
            {(["Patches", "Import", "Search"] as const).map((label) => {
              const Button = page === label ? DialogButtonPrimary : DialogButton;
              return (
                <Button key={label} aria-pressed={page === label} onClick={() => changePage(label)}>
                  <span
                    style={{
                      display: "inline-flex",
                      gap: 7,
                      alignItems: "center",
                      verticalAlign: "middle",
                    }}
                  >
                    <svg
                      width="16"
                      height="16"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.8"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      aria-hidden="true"
                    >
                      <path d={tools[label]} />
                    </svg>
                    {label}
                  </span>
                </Button>
              );
            })}
          </Focusable>
          <div className="pv-scroll" ref={scroll}>
            {license ? (
              <section>
                <div className="pv-title">Installer license agreement</div>
                <div style={{whiteSpace: "pre-wrap"}}>{license.text}</div>
                <Focusable className="pv-actions" flow-children="horizontal">
                  <DialogButton onClick={() => answerLicense("declined")}>Decline</DialogButton>
                  <DialogButtonPrimary onClick={() => answerLicense("accepted")}>Agree and install</DialogButtonPrimary>
                </Focusable>
              </section>
            ) : <div role="status" aria-live="polite">
              {busy || (loading ? "Reading Steam library…" : "")}
              {busy && <progress aria-label={busy} />}
            </div>}
            {error && <div role="alert">{error}</div>}
            {!game ? (
              !loading && (
                <DialogBodyText>
                  {error
                    ? "Could not load this game."
                    : "Install this game in Steam to manage its patches."}
                </DialogBodyText>
              )
            ) : (
              <>
                {page === "Patches" && (
                  <>
                    {parent && (
                      <PatchRow label={parent.name} description="Base game · Review its patches separately." childrenLayout="inline">
                        <DialogButton disabled={!!busy || !controller.getCachedGame(Number(parent.appid))}
                          onClick={() => controller.openGameModal(Number(parent.appid))}>
                          {controller.getCachedGame(Number(parent.appid)) ? "Base game patches" : "Base game not installed"}
                        </DialogButton>
                      </PatchRow>
                    )}
                    {installed.map((inst) => {
                      const receipt = inst.receipt;
                      const upd = liveUpdates[inst.receipt.patch_id];
                      const hasUpd = inst.update_available || Boolean(upd?.update_available);
                      const nextVer = upd?.latest_version || inst.latest_version;
                      const cleaned = !!receipt.installer && receipt.files.length === 0;
                      const ready = receipt.installer && !cleaned && !inst.installer_verified;
                      const changed = inst.state !== "healthy";
                      const status = changed
                        ? integrityBadgeText(inst.state)
                        : hasUpd
                        ? "Update available"
                        : cleaned && !inst.installer_verified
                        ? "Installation unverified"
                        : ready
                        ? "Installer ready"
                        : inst.installer_verified
                        ? "Installation verified"
                        : "Installed";
                      const details = [
                        sourceKindLabel(receipt.source_kind),
                        !["direct", "local"].includes(receipt.version) &&
                          !receipt.patch_name.endsWith(receipt.version) &&
                          "Version " + receipt.version,
                        receipt.installer ? null : receipt.files.length === 1 ? "1 file" : receipt.files.length + " files",
                      ].filter(Boolean);
                      if (cleaned) details.push("Installer deleted");
                      return (
                        <section className="pv-row" key={receipt.patch_id}>
                          <div className="pv-status">
                            <svg
                              width="19"
                              height="19"
                              viewBox="0 0 24 24"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.8"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              aria-hidden="true"
                            >
                              <circle cx="12" cy="12" r="10" />
                              <path
                                d={
                                  changed
                                    ? "M12 7v6m0 4h.01"
                                    : ready || hasUpd
                                    ? "M12 7v10m-4-4 4 4 4-4"
                                    : "m7 12 3 3 7-7"
                                }
                              />
                            </svg>
                            {status}
                          </div>
                          <div className="pv-title">{receipt.patch_name}</div>
                          <div>{details.join(" · ")}</div>
                          {receipt.detected && (
                            <div className="pv-note">
                              Updates tracked. No original backup.
                            </div>
                          )}
                          {ready && !busy && (
                            <div className="pv-note">
                              Installation unverified. Use Open wizard to review setup options.
                            </div>
                          )}
                          {upd && !ready && !hasUpd && <div className="pv-note">{upd.reason}</div>}
                          {receipt.launch_options_hint && (
                            <div className="pv-note">
                              Steam launch options: {receipt.launch_options_hint}
                            </div>
                          )}
                          {confirm === receipt.patch_id ? (
                            <>
                              <div role="alert" className="pv-note">
                                {cleaned
                                  ? "Stop tracking this patch? The installed game files will stay in place."
                                  : inst.installer_verified
                                  ? "Delete the staged installer? Your original download, game files and update tracking will stay in place."
                                  : receipt.installer
                                  ? "Remove the installer? Files it installed will stay in place."
                                  : "Remove this patch and restore the backed-up files?"}
                              </div>
                              <Focusable className="pv-actions" flow-children="horizontal">
                                <DialogButton onClick={() => setConfirm("")}>Cancel</DialogButton>
                                <DialogButton
                                  disabled={!!busy}
                                  onClick={() =>
                                    run("Removing…", async () => {
                                      if (inst.installer_verified && !cleaned) {
                                        if (!await controller.bridge.deleteInstaller(appid, receipt.patch_id))
                                          throw Error("The installer or patch changed. Refresh before deleting.");
                                        controller.notify("Installer deleted", game.name);
                                        return;
                                      }
                                      await controller.bridge.uninstallPatch(appid, receipt.patch_id);
                                      controller.notify(
                                        cleaned ? "Tracking stopped" : receipt.installer ? "Installer removed" : "Patch removed",
                                        game.name
                                      );
                                      await discover(true);
                                    })
                                  }
                                >
                                  {cleaned ? "Stop tracking" : inst.installer_verified ? "Delete installer" : receipt.installer ? "Remove installer" : "Remove and restore"}
                                </DialogButton>
                              </Focusable>
                            </>
                          ) : (
                            <Focusable className="pv-actions" flow-children="horizontal">
                              {inst.receipt.installer && !cleaned && (
                                <DialogButtonPrimary
                                  disabled={busy !== null || inst.state === "files_modified"}
                                  onClick={() =>
                                    run("Running installer…", async () => {
                                      await controller.bridge.launchInstaller(appid, inst.receipt.patch_id);
                                    })
                                  }
                                >
                                  {inst.installer_verified ? "Run again" : "Run installer"}
                                </DialogButtonPrimary>
                              )}
                              {inst.receipt.installer && !cleaned && (
                                <DialogButton disabled={!!busy || inst.state === "files_modified"}
                                  onClick={() => run("Opening wizard…", async () => {
                                    await controller.bridge.launchInstaller(appid, receipt.patch_id, true);
                                  })}>
                                  Open wizard
                                </DialogButton>
                              )}
                              {(hasUpd || (cleaned && !inst.installer_verified) || (!inst.receipt.detected && inst.state !== "healthy")) && (
                                <DialogButtonPrimary
                                  disabled={busy !== null}
                                  onClick={() =>
                                    run(`Updating ${inst.receipt.patch_name}…`, async () => {
                                      const r = await controller.bridge.updatePatch(
                                        appid,
                                        inst.receipt.patch_id
                                      );
                                      setLiveUpdates({});
                                      controller.notify(
                                        r.installer ? "Installer updated · Run to apply" : "Patch Updated",
                                        `${game.name} → ${r.version}`
                                      );
                                    })
                                  }
                                >
                                  {hasUpd ? `Update to ${nextVer || "Latest"}` : "Reapply"}
                                </DialogButtonPrimary>
                              )}
                              <DialogButton
                                disabled={busy !== null}
                                onClick={() =>
                                  run(
                                    `Checking ${inst.receipt.patch_name} for updates…`,
                                    async () => {
                                      const checks = await controller.bridge.checkUpdates(appid, true);
                                      const map: Record<string, PatchUpdateInfo> = {};
                                      for (const c of checks) map[c.patch_id] = c;
                                      setLiveUpdates(map);
                                      const found = checks.some((c) => c.update_available);
                                      controller.notify(
                                        "Update Check",
                                        found
                                          ? "New patch version available"
                                          : map[inst.receipt.patch_id]?.reason || "Could not verify release"
                                      );
                                    },
                                    false
                                  )
                                }
                              >
                                Check for updates
                              </DialogButton>
                              {!receipt.detected && (
                                <DialogButton
                                  disabled={!!busy}
                                  onClick={() => setConfirm(receipt.patch_id)}
                                >
                                  {cleaned ? "Stop tracking…" : inst.installer_verified ? "Delete installer…" : receipt.installer ? "Remove installer…" : "Uninstall…"}
                                </DialogButton>
                              )}
                            </Focusable>
                          )}
                        </section>
                      );
                    })}
                    {available.length > 0 && (
                      <DialogControlsSectionHeader>Available</DialogControlsSectionHeader>
                    )}
                    {available.map((patch) => {
                      const files = discovery?.repairs?.[patch.id];
                      const review = files && confirm === `repair:${patch.id}`;
                      const cat = patchCategoryLabel(patch);
                      const meta = [
                        cat,
                        sourceKindLabel(patch.source_kind),
                        patch.install_rules.python_installer ? "Isolated Python setup" : "",
                        patch.publisher !== sourceKindLabel(patch.source_kind) && patch.publisher,
                        patch.size_bytes ? formatBytes(patch.size_bytes) : "",
                      ]
                        .filter(Boolean)
                        .join(" · ");
                      return (
                        <PatchRow
                          key={patch.id}
                          label={patch.version === "direct" || patch.patch_name.includes(patch.version) ? patch.patch_name : `${patch.patch_name} (${patch.version})`}
                          description={files ? `${meta} · ${files.length} missing or different files` : `${meta}${patch.description ? ` — ${patch.description}` : ""}`}
                          childrenLayout={review ? "below" : "inline"}
                        >
                          {review && (
                            <div>
                              {patch.id === "gh-domainus-mgq-save-anywhere-patch" && (
                                <p>Requires Final Chapter with RogueTranslations Complete Updated Patch v1.1.</p>
                              )}
                              PatchVault will back up existing files and apply the full release. Review the differences below.
                              <ul className="pv-files">
                                {files.slice(0, 20).map(name => <li key={name}>{name}</li>)}
                                {files.length > 20 && <li>And {files.length - 20} more</li>}
                              </ul>
                              <DialogButton onClick={() => setConfirm("")}>Cancel</DialogButton>
                            </div>
                          )}
                          <DialogButtonPrimary
                            disabled={busy !== null}
                            onClick={() =>
                              files && !review ? setConfirm(`repair:${patch.id}`) :
                              run(`Installing ${patch.patch_name}…`, async () => {
                                const r = await controller.bridge.installPatch(appid, patch.id);
                                changePage("Patches");
                                const hint = r.launch_options_hint
                                  ? ` Launch option: ${r.launch_options_hint}`
                                  : "";
                                controller.notify(
                                  r.installer
                                    ? "Installer ready"
                                    : r.detected
                                    ? "Existing patch detected"
                                    : "Patch Installed",
                                  `${game.name}: ${r.files.length} file(s).${hint}`
                                );
                              })
                            }
                          >
                            {files ? (review ? "Back up and repair" : "Review repair") : "Install"}
                          </DialogButtonPrimary>
                        </PatchRow>
                      );
                    })}
                    {searching && !installed.length && (
                      <div role="status" className="pv-row">
                        Checking patch sources for {game.name}…
                      </div>
                    )}
                    {conflict && !available.length && !installed.length && (
                      <div role="alert">
                        Existing files may conflict with this patch. Review them before installing.
                      </div>
                    )}
                    {!installed.length &&
                      !available.length &&
                      !portals.length &&
                      !conflict &&
                      !searching &&
                      !discoveryError && (
                        <div className="pv-row">
                          <div className="pv-title">No automatic match</div>
                          Import a patch from a file or link, or search for another release.
                        </div>
                      )}
                    {controller.bridge.installKagura && !parent && !installed.length && !conflict && !searching &&
                      portals.some((p) => p.publisher === "Kagura Games") && (dependencies ? (
                      <PatchRow label="Kagura Games · Patch tools" description={dependencies.description}
                        childrenLayout="below">
                        <DialogButtonPrimary disabled={!!busy} onClick={() =>
                          run("Installing " + dependencies.names + "…", dependencies.install, false)
                        }>Install {dependencies.names}</DialogButtonPrimary>
                      </PatchRow>
                    ) : (
                      <PatchRow label="Kagura Games · English patch"
                        description={kagura
                          ? `${kagura.name} · ${formatBytes(kagura.size)}${kagura.requires_dlc ? " · Only use with the expansion installed." : ""}`
                          : controller.bridge.missingDependencies
                          ? "Try a direct download first. Firefox opens only when you choose verification."
                          : "Check Kagura for the matching English installer. If unavailable, use the publisher link and Import."}
                        childrenLayout="below">
                        {kagura?.requires_dlc && confirm !== "kubel-dlc" ? (
                          <DialogButton disabled={!!busy} onClick={() => setConfirm("kubel-dlc")}>
                            I have the expansion installed
                          </DialogButton>
                        ) : (
                          <DialogButtonPrimary disabled={!!busy} onClick={() => installKagura()}>
                            Download and run installer
                          </DialogButtonPrimary>
                        )}
                        {!kagura && controller.bridge.verifyKagura && (
                          <DialogButton disabled={!!busy} onClick={() => installKagura(true)}>
                            Verify in Firefox and install
                          </DialogButton>
                        )}
                      </PatchRow>
                    ))}
                    {!installed.length && !conflict && !searching && !dependencies && !kagura?.requires_dlc &&
                      discovery?.kagura_downloads?.map((file) => (
                        <PatchRow key={file.path} label={file.name}
                          description={`Downloads · ${formatBytes(file.size)} · Matched by filename only. Run only if you trust the source.`}
                          childrenLayout="below">
                          <DialogButton disabled={!!busy} onClick={() =>
                            run("Installing from Downloads…", async () => {
                              const current = await controller.bridge.discoverPatches(appid);
                              if (!current.kagura_downloads?.some((f) =>
                                f.path === file.path && f.changed === file.changed && f.size === file.size))
                                throw Error("The game or installer changed. Refresh before installing.");
                              const r = await controller.bridge.installLocal(appid, file.path);
                              if (r.installer) {
                                try {
                                  await controller.bridge.launchInstaller(appid, r.patch_id);
                                } finally {
                                  await reload();
                                }
                              }
                            })
                          }>Run local installer</DialogButton>
                        </PatchRow>
                      ))}
                    {portals.map(({ publisher, url, instructions }) => (
                      <PatchRow
                        key={url}
                        label={publisher}
                        description={instructions ? "Review the project’s installation instructions before applying this release." : "Download the patch in your browser, then return here to review the file."}
                        childrenLayout="inline"
                      >
                        <DialogButton disabled={!!busy} onClick={() => openPublisher(url, instructions)}>
                          {instructions ? "View release" : "Open browser"}
                        </DialogButton>
                      </PatchRow>
                    ))}
                    {discoveryError && <DialogBodyText>{discoveryError}</DialogBodyText>}
                    {discovery?.warnings.map((w) => (
                      <DialogBodyText key={w}>{w}</DialogBodyText>
                    ))}
                    {discovery && discovery.review.length > 0 && (
                      <PatchRow
                        label="Other possible matches"
                        description="Check the edition and source before installing."
                      >
                        <DialogButton
                          disabled={!!busy}
                          onClick={() => {
                            setArchiveQuery(discovery.title);
                            setArchiveRes({
                              query: discovery.title,
                              patches: discovery.review,
                              items_checked: new Set(discovery.review.map((p) => p.item_id)).size,
                            });
                            changePage("Search");
                          }}
                        >
                          Review ({discovery.review.length})
                        </DialogButton>
                      </PatchRow>
                    )}
                  </>
                )}
                {page === "Import" && (
                  <>
                    {/* Direct URL / GitHub / Local Import */}
                    <DialogControlsSection>
                      <div className="pv-title">Import a patch</div>
                      <div style={{ marginBottom: 16 }}>
                        Use a trusted source. Windows installers require a separate launch.
                      </div>
                      {since !== null && (
                        <div className="pv-row">
                          <div className="pv-title">Downloads</div>
                          <div role="status">{downloadNote}</div>
                          {downloads.map((file) => (
                            <PatchRow key={file.path} label={file.name}
                              description={`${formatBytes(file.size)} · Confirm this file is for ${game.name}.`}
                              childrenLayout="inline">
                              <DialogButton disabled={!!busy} onClick={() => importLocal(file.path, file)}>
                                Import
                              </DialogButton>
                            </PatchRow>
                          ))}
                        </div>
                      )}
                      <div className="pv-actions">
                        <DialogButton disabled={!!busy} onClick={() => {
                          setSince(0);
                          setScanNumber((value) => value + 1);
                        }}>
                          Recent downloads
                        </DialogButton>
                        {urlInput.trim().startsWith("https://") && (
                          <DialogButton disabled={!!busy} onClick={() => openPublisher(urlInput)}>Open browser</DialogButton>
                        )}
                      </div>
                      <TextField
                        label="Publisher, GitHub or download URL"
                        value={urlInput}
                        onChange={(e: React.ChangeEvent<HTMLInputElement>) => setUrlInput(e.target.value)}
                        inlineControls={
                          <DialogButton
                            style={{ width: "auto", minWidth: "112px", flexShrink: 0 }}
                            disabled={busy !== null || !urlInput.trim()}
                            onClick={() =>
                              run("Downloading & installing patch…", async () => {
                                const r = await controller.bridge.installUrl(appid, urlInput.trim());
                                controller.notify(
                                  r.installer
                                    ? "Installer ready"
                                    : r.detected
                                    ? "Existing patch detected"
                                    : "Patch Installed",
                                  `${r.patch_name} (${r.files.length} files)`
                                );
                                setUrlInput("");
                                changePage("Patches");
                              })
                            }
                          >
                            Install
                          </DialogButton>
                        }
                      />

                      <TextField
                        label="Local archive, installer or folder path"
                        value={localInput}
                        onChange={(e: React.ChangeEvent<HTMLInputElement>) => setLocalInput(e.target.value)}
                        inlineControls={
                          <DialogButton
                            style={{ width: "auto", minWidth: "112px", flexShrink: 0 }}
                            disabled={busy !== null || !localInput.trim()}
                            onClick={() => importLocal(localInput.trim())}
                          >
                            Import
                          </DialogButton>
                        }
                      />
                    </DialogControlsSection>

                    {/* Unbound JAST / Personal GitHub Patches */}
                    {unbound.length > 0 && (
                      <DialogControlsSection>
                        <DialogControlsSectionHeader>
                          Other account and GitHub patches
                        </DialogControlsSectionHeader>
                        {unbound.map((patch) => (
                          <PatchRow
                            key={patch.id}
                            label={patch.patch_name}
                            description={`${sourceKindLabel(patch.source_kind)} · ${patch.publisher}`}
                            childrenLayout="inline"
                          >
                            <DialogButton
                              disabled={busy !== null}
                              onClick={() =>
                                run(`Installing ${patch.patch_name}…`, async () => {
                                  const r = await controller.bridge.installPatch(appid, patch.id);
                                  changePage("Patches");
                                  controller.notify(
                                    r.installer
                                      ? "Installer ready"
                                      : r.detected
                                      ? "Existing patch detected"
                                      : "Patch Installed",
                                    `${r.files.length} file(s) applied`
                                  );
                                })
                              }
                            >
                              Apply here
                            </DialogButton>
                          </PatchRow>
                        ))}
                      </DialogControlsSection>
                    )}
                  </>
                )}
                {page === "Search" && (
                  <>
                    <DialogControlsSection>
                      <div className="pv-title">Search Archive.org</div>
                      <div style={{ marginBottom: 12 }}>
                        Find translations, restoration patches and append disks.
                      </div>
                      <TextField
                        label="Game title or Archive.org link"
                        value={archiveQuery}
                        onChange={(e: React.ChangeEvent<HTMLInputElement>) => {
                          setArchiveQuery(e.target.value);
                          setArchiveRes(null);
                        }}
                        inlineControls={
                          <DialogButton
                            style={{ width: "auto", minWidth: "128px", flexShrink: 0 }}
                            disabled={busy !== null || !(archiveQuery.trim() || game.name)}
                            onClick={() =>
                              run(
                                "Searching Archive.org…",
                                async () => {
                                  const q = archiveQuery.trim() || game.name;
                                  const res = await controller.bridge.searchArchiveOrg(q, 5);
                                  setArchiveRes(res);
                                  if (res.patches.length === 0) {
                                    controller.notify(
                                      "Archive.org",
                                      `No patches or append disks found for "${q}"`
                                    );
                                  }
                                },
                                false
                              )
                            }
                          >
                            Search
                          </DialogButton>
                        }
                      />
                      {archiveRes &&
                        (archiveRes.patches.length === 0 ? (
                          <PatchRow
                            label="No Archive.org patches found"
                            description={`Checked ${archiveRes.items_checked} item(s) for "${archiveRes.query}".`}
                          />
                        ) : (
                          archiveRes.patches.map((item) => {
                            const cat = patchCategoryLabel({ category: item.category, tags: [] });
                            const meta = [
                              cat,
                              formatBytes(item.size_bytes),
                              `archive.org/${item.item_id}`,
                              item.is_exe_installer ? "Windows installer" : "",
                            ]
                              .filter(Boolean)
                              .join(" · ");
                            return (
                              <section className="pv-row" key={`${item.item_id}-${item.file_path}`}>
                                <div className="pv-title">{item.file_name}</div>
                                <div>{item.item_title}</div>
                                <div className="pv-note">{meta}</div>
                                <Focusable className="pv-actions" flow-children="horizontal">
                                  <DialogButtonPrimary
                                    disabled={busy !== null}
                                    onClick={() =>
                                      run(`Preparing ${item.file_name}…`, async () => {
                                        const r = await controller.bridge.installUrl(
                                          appid,
                                          item.download_url
                                        );
                                        changePage("Patches");
                                        const hint = r.launch_options_hint
                                          ? ` ${r.launch_options_hint}`
                                          : "";
                                        controller.notify(
                                          r.installer
                                            ? "Installer ready"
                                            : r.detected
                                            ? "Existing patch detected"
                                            : "Patch installed",
                                          `${r.patch_name} (${r.files.length} file(s)).${hint}`
                                        );
                                      })
                                    }
                                  >
                                    {item.is_exe_installer ? "Prepare installer" : "Install"}
                                  </DialogButtonPrimary>
                                  <DialogButton
                                    disabled={busy !== null}
                                    onClick={() => {
                                      setUrlInput(item.download_url);
                                      changePage("Import");
                                    }}
                                  >
                                    Use link
                                  </DialogButton>
                                </Focusable>
                              </section>
                            );
                          })
                        ))}
                    </DialogControlsSection>
                    <DialogControlsSection>
                      <DialogControlsSectionHeader>VNDB releases</DialogControlsSectionHeader>
                      {vndb?.adult_releases.map((release) => (
                        <PatchRow
                          key={release.id}
                          label={release.title}
                          description={[
                            release.official
                              ? "Official"
                              : release.is_fan_translation
                              ? "Fan translation"
                              : "Community",
                            ...release.producers,
                          ].join(" · ")}
                        >
                          {release.official_url && (
                            <DialogButton
                              disabled={!!busy}
                              onClick={() => {
                                setUrlInput(release.official_url!);
                                changePage("Import");
                              }}
                            >
                              Use link
                            </DialogButton>
                          )}
                        </PatchRow>
                      ))}
                      <DialogButton
                        disabled={!!busy}
                        onClick={() =>
                          run(
                            "Checking VNDB…",
                            async () => {
                              const res = await controller.bridge.lookupVndb(appid, game.name);
                              setVndb(res);
                              if (!res?.adult_releases.length) setError("No matching VNDB releases.");
                            },
                            false
                          )
                        }
                      >
                        {vndb ? "Refresh VNDB" : "Check VNDB"}
                      </DialogButton>
                    </DialogControlsSection>
                  </>
                )}
              </>
            )}
          </div>
          <div className="pv-rule" />
          <Focusable className="pv-foot" flow-children="horizontal">
            {game && page === "Patches" ? (
              <DialogButton disabled={searching || !!busy} onClick={() => discover(true)}>
                {searching ? "Finding patches…" : "Refresh matches"}
              </DialogButton>
            ) : (
              <span />
            )}
            <DialogButton onClick={closeModal}>Close</DialogButton>
          </Focusable>
        </div>
      </DialogBody>
    </ModalRoot>
  );
};

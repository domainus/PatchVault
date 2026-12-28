import React, { useCallback, useEffect, useState } from "react";
import { formatBytes, integrityBadgeText, patchCategoryLabel, sourceKindLabel } from "./bridge";
import { useDependencies } from "./useDependencies";
import type { PatchVaultController } from "./controller";
import type { SteamNativeKit } from "./steamContextMenu";
import type {
  AccountProvider,
  AccountSummary,
  ArchiveOrgSearchResult,
  CoreStatus,
  LibraryScanResult,
  PatchVaultConfig,
  VndbPatchHint,
} from "./types";

function errText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/**
 * 100% Native Steam Settings / Quick Access panel shared by Decky Loader and Millennium v3.
 * Uses ONLY native Steam components (`PanelSection`, `PanelSectionRow`, `Field`, `ButtonItem`,
 * `TextField`, `DropdownItem`) with zero custom CSS so it automatically inherits Valve's native
 * Steam UI, CSS Loader themes, and Millennium themes (including Steam Enhanced).
 */
export const NativeSettingsPanel: React.FC<{
  controller: PatchVaultController;
  kit: SteamNativeKit;
  compact?: boolean;
}> = ({ controller, kit, compact = false }) => {
  const {
    PanelSection,
    PanelSectionRow,
    Field,
    ButtonItem,
    ToggleField,
    TextField,
    DropdownItem,
    DialogButton,
    ModalRoot,
    DialogHeader,
    DialogBody,
    DialogControlsSection,
    Focusable,
  } = kit;

  const [view, setView] = useState("Library");
  const [status, setStatus] = useState<CoreStatus | null>(null);
  const [library, setLibrary] = useState<LibraryScanResult>(() => ({
    games: controller.getCachedGames(),
    unbound_patches: [],
  }));
  const [sources, setSources] = useState<PatchVaultConfig | null>(null);
  const [accounts, setAccounts] = useState<AccountSummary[]>([]);
  const dependencies = useDependencies(controller);
  const [busy, setBusy] = useState<string | null>(null);
  const [lastError, setLastError] = useState<string | null>(null);

  // Archive.org & VNDB quick discovery (works for Steam and non-Steam games like Kamidori)
  const [discoverQuery, setDiscoverQuery] = useState("");
  const [archiveResult, setArchiveResult] = useState<ArchiveOrgSearchResult | null>(null);
  const [vndbResult, setVndbResult] = useState<VndbPatchHint | null>(null);

  // Sources inputs
  const [ghUser, setGhUser] = useState("");
  const [ghTopic, setGhTopic] = useState("patchvault");
  const [ghRepo, setGhRepo] = useState("");
  const [feedName, setFeedName] = useState("");
  const [feedUrl, setFeedUrl] = useState("");

  // Accounts inputs
  const [jastEmail, setJastEmail] = useState("");
  const [jastPassword, setJastPassword] = useState("");
  const [sessionProvider, setSessionProvider] = useState<AccountProvider>("johren");
  const [sessionLabel, setSessionLabel] = useState("");
  const [sessionSecret, setSessionSecret] = useState("");

  const reload = useCallback(
    async (forceScan = false) => {
      try {
        setLastError(null);
        const s = await controller.bridge.getStatus();
        setStatus(s);
        const src = await controller.bridge.getSources();
        setSources(src);
        const accts = await controller.bridge.listAccounts();
        setAccounts(accts);
        if (forceScan || controller.getCachedGames().length === 0) {
          const lib = await controller.refreshCache();
          setLibrary(lib);
        } else {
          setLibrary({ games: controller.getCachedGames(), unbound_patches: [] });
        }
      } catch (err) {
        const msg = errText(err);
        setLastError(msg);
        controller.notify("PatchVault", msg);
      }
    },
    [controller]
  );

  useEffect(() => {
    reload(false);
    return controller.subscribe(() => {
      setLibrary((prev) => ({ ...prev, games: controller.getCachedGames() }));
      controller.bridge
        .getStatus()
        .then(setStatus)
        .catch(() => {});
    });
  }, [reload, controller]);

  const run = async (label: string, fn: () => Promise<void>) => {
    setBusy(label);
    setLastError(null);
    try {
      await fn();
      await reload(true);
    } catch (err) {
      const msg = errText(err);
      setLastError(msg);
      controller.notify("PatchVault", msg);
    } finally {
      setBusy(null);
    }
  };

  const openGamePickerModal = () => {
    let modalHandle: { Close?: () => void } | undefined;
    const dismiss = (closeModal?: () => void) => {
      closeModal?.();
      modalHandle?.Close?.();
    };
    const GamePickerModal: React.FC<{ closeModal?: () => void }> = ({ closeModal }) => {
      const [q, setQ] = useState("");
      const lower = q.trim().toLowerCase();
      const matches = library.games
        .filter((g) => !lower || g.name.toLowerCase().includes(lower) || String(g.appid).includes(lower))
        .sort((a, b) => a.name.localeCompare(b.name));
      const [limit, setLimit] = useState(25);

      return (
        <ModalRoot closeModal={() => dismiss(closeModal)} onCancel={() => dismiss(closeModal)}>
          <DialogHeader>Choose a game</DialogHeader>
          <DialogBody>
            <DialogControlsSection>
              <TextField
                label="Search by name or Steam ID"
                value={q}
                onChange={(e: React.ChangeEvent<HTMLInputElement>) => setQ(e.target.value)}
              />
              {!matches.length && (
                <Field label="No games found" description="Try another title or Steam ID." />
              )}
              {matches.slice(0, limit).map((g) => (
                <Field
                  key={g.appid}
                  label={g.name}
                  description={
                    g.installed_patches.length > 0
                      ? g.installed_patches[0].receipt.installer &&
                        !g.installed_patches[0].installer_verified
                        ? g.installed_patches[0].receipt.files.length ? "Installer ready" : "Installation unverified"
                        : `Patched (${g.installed_patches[0].receipt.version})`
                      : g.available_patches.length > 0
                      ? `${sourceKindLabel(g.available_patches[0].source_kind)} patch available`
                      : `AppID ${g.appid}`
                  }
                  childrenLayout="inline"
                >
                  <DialogButton
                    onClick={() => {
                      dismiss(closeModal);
                      setTimeout(() => controller.openGameModal(g.appid), 80);
                    }}
                  >
                    Open
                  </DialogButton>
                </Field>
              ))}
              {matches.length > limit && (
                <DialogButton onClick={() => setLimit(limit + 25)}>Show more games</DialogButton>
              )}
            </DialogControlsSection>
            <Focusable style={{ display: "flex", justifyContent: "flex-end", marginTop: "8px" }}>
              <DialogButton onClick={() => dismiss(closeModal)}>Close</DialogButton>
            </Focusable>
          </DialogBody>
        </ModalRoot>
      );
    };
    modalHandle = kit.showModal(<GamePickerModal />, controller.getModalParent(), {
      strTitle: "PatchVault — Owned Games",
      bNeverPopOut: true,
    });
  };

  const matchedGames = library.games.filter(
    (g) => g.installed_patches.length > 0 || g.available_patches.length > 0
  );

  const providerOptions: Array<{ data: AccountProvider; label: string }> = [
    { data: "johren", label: "Johren / Shiravune (Session Cookie)" },
    { data: "denpasoft", label: "Denpasoft (Session Cookie)" },
    { data: "manga_gamer", label: "MangaGamer (Session Cookie)" },
    { data: "github", label: "GitHub (Personal Access Token)" },
    { data: "custom", label: "Custom Domain (Cookie / Token)" },
  ];

  return (
    <>
      <PanelSection title="PatchVault">
        <PanelSectionRow>
          <DropdownItem
            label="View"
            selectedOption={view}
            rgOptions={["Library", "Search", "Sources", "Accounts"].map((data) => ({ data, label: data }))}
            onChange={(option: { data: string }) => setView(option.data)}
          />
        </PanelSectionRow>
        {dependencies && (
          <PanelSectionRow>
            <ButtonItem layout="below" label="Patch tools" description={dependencies.description}
              disabled={!!busy}
              onClick={() => run("Installing " + dependencies.names + "…", dependencies.install)}>
              Install {dependencies.names}
            </ButtonItem>
          </PanelSectionRow>
        )}
        {sources && view === "Library" && (
          <PanelSectionRow>
            <ToggleField
              label="Delete installers after setup"
              description="After a verified background install, remove PatchVault’s copies. Keep original downloads and update tracking."
              checked={!!sources.delete_verified_installers}
              disabled={!!busy}
              onChange={(enabled: boolean) => run("Saving preference…", async () => {
                const current = await controller.bridge.getSources();
                setSources(await controller.bridge.updateSources({ ...current, delete_verified_installers: enabled }));
              })}
            />
          </PanelSectionRow>
        )}
        {(busy || lastError) && (
          <PanelSectionRow>
            <div role={lastError ? "alert" : "status"} style={{ overflowWrap: "anywhere" }}>
              {busy || lastError}
            </div>
          </PanelSectionRow>
        )}
      </PanelSection>
      {view === "Library" && (
        <>
          <PanelSection title="Library">
            <PanelSectionRow>
              <ButtonItem
                layout="below"
                onClick={openGamePickerModal}
                label={
                  status
                    ? library.games.length +
                      " games · " +
                      status.installed_patches_count +
                      " patches tracked"
                    : "Reading library…"
                }
                description="You can also choose Patches from a game’s gear menu."
              >
                Browse games
              </ButtonItem>
            </PanelSectionRow>
            <PanelSectionRow>
              <ButtonItem
                layout="below"
                disabled={busy !== null}
                onClick={() =>
                  run("Syncing feeds, GitHub & accounts…", async () => {
                    const res = await controller.bridge.refreshCatalog();
                    controller.notify("Catalog Synced", `${res.patches.length} patch(es) loaded`);
                  })
                }
              >
                Sync sources
              </ButtonItem>
            </PanelSectionRow>
            <PanelSectionRow>
              <ButtonItem
                layout="below"
                disabled={busy !== null}
                onClick={() =>
                  run("Checking installed patches for updates…", async () => {
                    const checks = await controller.bridge.checkUpdates(undefined, true);
                    const outdated = checks.filter((c) => c.update_available);
                    if (outdated.length === 0) {
                      const failed = checks.filter((c) => c.reason.startsWith("Could not verify")).length;
                      controller.notify(
                        "Update Check",
                        failed
                          ? `Could not verify ${failed} of ${checks.length} patches`
                          : `No updates found for ${checks.length} patches`
                      );
                    } else {
                      const res = await controller.bridge.updateAllPatches();
                      const ok = res.filter((r) => r.ok).length;
                      controller.notify("Patches Updated", `Updated ${ok}/${res.length} patch(es)`);
                    }
                  })
                }
              >
                Update all patches
              </ButtonItem>
            </PanelSectionRow>
          </PanelSection>

          {/* Matched & Patched Games */}
          <PanelSection title={`Games with patches (${matchedGames.length})`}>
            {matchedGames.length === 0 ? (
              <PanelSectionRow>
                <Field
                  label="No patches matched yet"
                  description="Browse a game to find patches or add a catalog in Sources."
                />
              </PanelSectionRow>
            ) : (
              matchedGames.slice(0, compact ? 8 : 25).map((game) => {
                const inst = game.installed_patches[0];
                const avail = game.available_patches.find(
                  (p) => !game.installed_patches.some((i) => i.receipt.patch_id === p.id)
                );
                const desc = inst
                  ? `${inst.receipt.patch_name} (${inst.receipt.version} · ${
                      inst.receipt.installer && !inst.installer_verified
                        ? inst.receipt.files.length ? "Installer ready" : "Installation unverified"
                        : integrityBadgeText(inst.state)
                    })`
                  : avail
                  ? `${avail.patch_name} · ${sourceKindLabel(avail.source_kind)}`
                  : "";
                return (
                  <PanelSectionRow key={game.appid}>
                    <ButtonItem
                      layout="below"
                      label={game.name}
                      description={desc}
                      onClick={() => controller.openGameModal(game.appid)}
                    >
                      Manage patches
                    </ButtonItem>
                  </PanelSectionRow>
                );
              })
            )}
          </PanelSection>
        </>
      )}
      {view === "Search" && (
        <PanelSection title="Patch search">
          <PanelSectionRow>
            <TextField
              label="Game title or Archive.org link"
              value={discoverQuery}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setDiscoverQuery(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busy !== null || !discoverQuery.trim()}
              onClick={() =>
                run(`Searching Archive.org & VNDB for "${discoverQuery.trim()}"…`, async () => {
                  const q = discoverQuery.trim();
                  const [arch, vndb] = await Promise.all([
                    controller.bridge.searchArchiveOrg(q, 5),
                    controller.bridge.lookupVndb(undefined, q).catch(() => null),
                  ]);
                  setArchiveResult(arch);
                  setVndbResult(vndb);
                  controller.notify(
                    "Patch Discovery",
                    `Archive.org: ${arch.patches.length} file(s)${vndb ? ` · VNDB: ${vndb.vn_id}` : ""}`
                  );
                })
              }
            >
              Search Archive.org &amp; VNDB
            </ButtonItem>
          </PanelSectionRow>
          {vndbResult && (
            <PanelSectionRow>
              <Field
                label={`VNDB: ${vndbResult.vn_title} (${vndbResult.vn_id})`}
                description={
                  vndbResult.adult_releases
                    .slice(0, 3)
                    .map(
                      (r) =>
                        `${r.title} (${r.producers.join(", ") || "Community"})${
                          r.official_url ? ` — ${r.official_url}` : ""
                        }`
                    )
                    .join(" · ") || "No English patches listed"
                }
              />
            </PanelSectionRow>
          )}
          {archiveResult &&
            (archiveResult.patches.length === 0 ? (
              <PanelSectionRow>
                <Field
                  label="No Archive.org patches matched"
                  description={`Checked ${archiveResult.items_checked} item(s) for "${archiveResult.query}".`}
                />
              </PanelSectionRow>
            ) : (
              archiveResult.patches.slice(0, 8).map((p, idx) => (
                <PanelSectionRow key={`${p.item_id}-${p.file_path}`}>
                  <Field
                    label={`${idx + 1}. ${p.file_name}`}
                    description={[
                      patchCategoryLabel({ category: p.category, tags: [] }),
                      formatBytes(p.size_bytes),
                      `archive.org/${p.item_id}`,
                      p.locale_hint ? "Run w/ JP locale" : "",
                      p.download_url,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  />
                </PanelSectionRow>
              ))
            ))}
        </PanelSection>
      )}
      {view === "Sources" && (
        <PanelSection title="GitHub Patches & Catalog Feeds">
          <PanelSectionRow>
            <TextField
              label="GitHub username or organization"
              value={ghUser}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setGhUser(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <TextField
              label="Topic Filter (default: patchvault)"
              value={ghTopic}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setGhTopic(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busy !== null || !ghUser.trim()}
              onClick={() =>
                run("Adding GitHub user…", async () => {
                  await controller.bridge.addGithubUser(ghUser.trim(), ghTopic.trim() || undefined);
                  await controller.bridge.refreshCatalog();
                  controller.notify("GitHub Added", `Synced public repos for ${ghUser.trim()}`);
                  setGhUser("");
                })
              }
            >
              Add GitHub User &amp; Sync
            </ButtonItem>
          </PanelSectionRow>

          <PanelSectionRow>
            <TextField
              label="Pin Specific GitHub Repo (owner/repo)"
              value={ghRepo}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setGhRepo(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busy !== null || !ghRepo.includes("/")}
              onClick={() =>
                run("Adding GitHub repo…", async () => {
                  const [owner, repo] = ghRepo.trim().split("/");
                  await controller.bridge.addGithubRepo(owner, repo);
                  await controller.bridge.refreshCatalog();
                  controller.notify("Repo Added", `${owner}/${repo}`);
                  setGhRepo("");
                })
              }
            >
              Add Repo &amp; Sync
            </ButtonItem>
          </PanelSectionRow>

          <PanelSectionRow>
            <TextField
              label="Catalog Feed Name"
              value={feedName}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setFeedName(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <TextField
              label="Catalog Feed JSON URL"
              value={feedUrl}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setFeedUrl(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busy !== null || !feedName.trim() || !feedUrl.trim()}
              onClick={() =>
                run("Subscribing to catalog feed…", async () => {
                  await controller.bridge.addFeed(feedName.trim(), feedUrl.trim());
                  await controller.bridge.refreshCatalog();
                  controller.notify("Feed Added", feedName.trim());
                  setFeedName("");
                  setFeedUrl("");
                })
              }
            >
              Subscribe &amp; Sync Feed
            </ButtonItem>
          </PanelSectionRow>

          {sources?.github_users.map((u) => (
            <PanelSectionRow key={u.username}>
              <Field label={`GitHub: @${u.username}`} description={`Topic: ${u.topic || "patchvault"}`} />
            </PanelSectionRow>
          ))}
          {sources?.github_repos.map((r) => (
            <PanelSectionRow key={`${r.owner}/${r.repo}`}>
              <Field label={`Repo: ${r.owner}/${r.repo}`} />
            </PanelSectionRow>
          ))}
          {sources?.feeds.map((f) => (
            <PanelSectionRow key={f.url}>
              <Field label={`Feed: ${f.name}`} description={f.url} />
            </PanelSectionRow>
          ))}
        </PanelSection>
      )}
      {view === "Accounts" && (
        <PanelSection title="Connected accounts">
          <PanelSectionRow>
            <TextField
              label="JAST USA Email"
              value={jastEmail}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setJastEmail(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <TextField
              label="JAST USA password"
              bIsPassword={true}
              value={jastPassword}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setJastPassword(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busy !== null || !jastEmail.trim() || !jastPassword}
              onClick={() =>
                run("Signing into JAST USA…", async () => {
                  await controller.bridge.loginJast(jastEmail.trim(), jastPassword);
                  setJastPassword("");
                  await controller.bridge.refreshCatalog();
                  controller.notify("JAST USA Signed In", "Owned 18+ patches synced");
                })
              }
            >
              Sign In to JAST USA &amp; Sync
            </ButtonItem>
          </PanelSectionRow>

          <PanelSectionRow>
            <DropdownItem
              label="Other Storefront / GitHub Token"
              rgOptions={providerOptions}
              selectedOption={sessionProvider}
              onChange={(opt: { data: AccountProvider }) => setSessionProvider(opt.data)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <TextField
              label="Account Label (optional)"
              value={sessionLabel}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setSessionLabel(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <TextField
              label={
                sessionProvider === "github" ? "GitHub Personal Access Token" : "Session Cookie Header"
              }
              bIsPassword={true}
              value={sessionSecret}
              onChange={(e: React.ChangeEvent<HTMLInputElement>) => setSessionSecret(e.target.value)}
            />
          </PanelSectionRow>
          <PanelSectionRow>
            <ButtonItem
              layout="below"
              disabled={busy !== null || !sessionSecret.trim()}
              onClick={() =>
                run("Saving storefront credentials…", async () => {
                  await controller.bridge.saveSession({
                    provider: sessionProvider,
                    label: sessionLabel.trim() || undefined,
                    bearer_token: sessionProvider === "github" ? sessionSecret.trim() : undefined,
                    cookie_header: sessionProvider !== "github" ? sessionSecret.trim() : undefined,
                  });
                  setSessionSecret("");
                  controller.notify("Account Saved", `Credentials stored for ${sessionProvider}`);
                })
              }
            >
              Save Storefront Session
            </ButtonItem>
          </PanelSectionRow>

          {accounts.map((acct) => (
            <PanelSectionRow key={`${acct.provider}-${acct.label}`}>
              <ButtonItem
                layout="below"
                disabled={busy !== null}
                label={`${acct.display_name} — ${acct.label}`}
                description={`${acct.auth_kind} · ${acct.domains.join(", ")}`}
                onClick={() =>
                  run(`Signing out of ${acct.display_name}…`, async () => {
                    await controller.bridge.logoutAccount(acct.provider, acct.label);
                    controller.notify("Signed Out", acct.display_name);
                  })
                }
              >
                Sign Out
              </ButtonItem>
            </PanelSectionRow>
          ))}
        </PanelSection>
      )}
    </>
  );
};

import { callable, toaster } from "@decky/api";
import { ButtonItem, DialogBody, DialogButton, DialogButtonPrimary, DialogHeader, DropdownItem,
  Focusable, ModalRoot, PanelSection, PanelSectionRow, showModal, staticClasses } from "@decky/ui";
import { useState, useSyncExternalStore } from "react";

type Release = {
  version: string;
  url: string;
  sha256: string;
  notes: string;
  action: "Update" | "Reinstall" | "Downgrade";
};
type Catalog = { current: string; releases: Release[]; limited: boolean };
type State = { catalog?: Catalog; busy?: boolean; failed?: boolean };
const fetchReleases = callable<[], Catalog>("plugin_releases");
let state: State = {};
const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
function publish(next: State) {
  state = next;
  listeners.forEach(listener => listener());
}
function useUpdates() {
  return useSyncExternalStore(subscribe, () => state);
}
async function refresh() {
  if (state.busy) return;
  publish({ catalog: state.catalog, busy: true });
  try {
    publish({ catalog: await fetchReleases() });
  } catch {
    publish({ catalog: state.catalog, failed: true });
  }
}

export function startUpdates() {
  void refresh();
  const timer = setInterval(refresh, 6 * 60 * 60 * 1000);
  return () => clearInterval(timer);
}

export function PluginTitle() {
  const latest = useUpdates().catalog?.releases[0];
  return <div className={staticClasses.Title}>PatchVault{latest?.action === "Update" && " • Update available"}</div>;
}

export function PluginUpdater() {
  const { catalog } = useUpdates();
  const latest = catalog?.releases[0];
  return <PanelSection title={catalog ? `PatchVault v${catalog.current}` : "PatchVault"}>
    <PanelSectionRow>
      <ButtonItem layout="below" onClick={() => showModal(<ReleaseDialog />)}>
        {latest?.action === "Update" ? `Update to v${latest.version}` : "Plugin updates"}
      </ButtonItem>
    </PanelSectionRow>
  </PanelSection>;
}

async function install(release: Release, close: () => void) {
  // Decky verifies the digest and owns the confirmation and plugin reload.
  const backend = (window as unknown as { DeckyBackend: {
    call(route: string, ...args: unknown[]): Promise<unknown>;
  }}).DeckyBackend;
  try {
    await backend.call("utilities/install_plugin", release.url, "PatchVault", release.version,
      release.sha256, { Update: 2, Reinstall: 1, Downgrade: 3 }[release.action]);
    close();
  } catch {
    toaster.toast({ title: "PatchVault", body: "Decky could not start the installation." });
  }
}

function ReleaseDialog({ closeModal = () => {} }: { closeModal?: () => void }) {
  const { catalog, busy, failed } = useUpdates();
  const [selected, select] = useState("");
  const [installing, setInstalling] = useState(false);
  const release = catalog?.releases.find(r => r.version === selected) ?? catalog?.releases[0];
  return <ModalRoot onCancel={closeModal} closeModal={closeModal}>
    <DialogHeader>PatchVault updates</DialogHeader>
    <DialogBody>
      <Focusable flow-children="vertical" style={{display:"flex", flexDirection:"column", gap:10}}>
        {catalog && <div>Installed v{catalog.current} · Latest stable v{catalog.releases[0].version}</div>}
        {failed && <div>Could not check GitHub. Try again later.</div>}
        {catalog?.limited && <div>GitHub rate limit reached. Only the latest release is available.</div>}
        <DialogButton disabled={busy || installing} onClick={() => { select(""); void refresh(); }}>
          {busy ? "Checking…" : "Check for updates"}
        </DialogButton>
        {catalog && release && <>
          <DropdownItem label="Version" selectedOption={release.version}
            rgOptions={catalog.releases.map(r => ({label: "v" + r.version, data: r.version}))}
            onChange={option => select(option.data)} />
          {release.action === "Downgrade" && <div>Older versions may remove the built-in updater.</div>}
          <DialogButtonPrimary disabled={busy || installing || failed} onClick={() => {
            setInstalling(true);
            void install(release, closeModal).finally(() => setInstalling(false));
          }}>{release.action} v{release.version}</DialogButtonPrimary>
          <Focusable tabIndex={0} style={{whiteSpace:"pre-wrap", overflowY:"auto", maxHeight:"28vh"}}>
            {release.notes.replace(/^#+ /gm, "").replace(/\*\*/g, "") || "No release notes available."}
          </Focusable>
        </>}
      </Focusable>
    </DialogBody>
  </ModalRoot>;
}

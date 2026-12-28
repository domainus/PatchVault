import React from "react";
import type { Discovery, SteamGame } from "./types";

/**
 * Subset of native Steam UI utilities shared identically by both
 * `@decky/ui` (Decky Loader) and `millennium` (Millennium v3).
 */
export interface SteamNativeKit {
  afterPatch: (
    object: any,
    property: string,
    handler: (args: any[], ret: any) => any
  ) => { unpatch?: () => void } | undefined;
  findModuleByExport: (filter: (e: any) => boolean) => any;
  fakeRenderComponent: (fn: Function) => any;
  findInTree: (parent: any, filter: (el: any) => boolean, opts: { walkable: string[] }) => any;
  findInReactTree: (node: any, filter: (el: any) => boolean) => any;
  MenuGroup: React.ComponentType<any>;
  MenuItem: React.ComponentType<any>;
  showModal: (modal: React.ReactNode, parent?: EventTarget, props?: Record<string, any>) => any;
  ModalRoot: React.ComponentType<any>;
  DialogHeader: React.ComponentType<any>;
  DialogBody: React.ComponentType<any>;
  DialogBodyText: React.ComponentType<any>;
  DialogControlsSection: React.ComponentType<any>;
  DialogControlsSectionHeader: React.ComponentType<any>;
  DialogButton: React.ComponentType<any>;
  DialogButtonPrimary: React.ComponentType<any>;
  PanelSection: React.ComponentType<any>;
  PanelSectionRow: React.ComponentType<any>;
  Field: React.ComponentType<any>;
  ButtonItem: React.ComponentType<any>;
  TextField: React.ComponentType<any>;
  DropdownItem: React.ComponentType<any>;
  ToggleField: React.ComponentType<any>;
  Focusable: React.ComponentType<any>;
}

export interface ContextMenuCallbacks {
  discover(appid: number): Promise<Discovery>;
  getGame(appid: number): SteamGame | undefined;
  onOpenGameModal(appid: number): void;
  onQuickInstall(appid: number, patchId: string): void;
  onQuickUpdate(appid: number, patchId: string): void;
}

const MENU_KEY = "patchvault-context-menu-entry";

function isAppContextMenu(kit: SteamNativeKit, items: any): boolean {
  if (!Array.isArray(items) || items.length === 0) return false;
  return Boolean(
    kit.findInReactTree(items, (x: any) => {
      const sel = x?.props?.onSelected?.toString?.() ?? x?.onSelected?.toString?.() ?? "";
      return (
        sel.includes("launchSource") ||
        sel.includes("AppProperties") ||
        sel.includes("BrowseLocalFiles") ||
        sel.includes("AddDesktopShortcut") ||
        typeof x?.app?.appid === "number"
      );
    })
  );
}

function extractAppId(kit: SteamNativeKit, componentOrItems: any, owner?: any): number | null {
  const fromOwner = owner?.pendingProps?.overview?.appid;
  if (typeof fromOwner === "number" && fromOwner !== 0) return fromOwner >>> 0;

  if (Array.isArray(componentOrItems)) {
    const parentOverview = componentOrItems.find(
      (x: any) => typeof x?._owner?.pendingProps?.overview?.appid === "number"
    );
    if (parentOverview) return parentOverview._owner.pendingProps.overview.appid;
  }

  // Oct 2025 / 2026 Steam Desktop & GamepadUI client layout
  const found = kit.findInTree(
    componentOrItems,
    (x: any) => typeof x?.app?.appid === "number" || typeof x?.overview?.appid === "number",
    { walkable: ["props", "children", "_owner", "pendingProps"] }
  );
  return found?.app?.appid ?? found?.overview?.appid ?? null;
}

/**
 * Bind both `onClick` (Desktop Steam mouse) and `onSelected` (Decky / Big Picture gamepad)
 * with a short guard so the action fires reliably on both platforms and never double-fires.
 */
function menuActionProps(fn: () => void) {
  let lastFired = 0;
  const trigger = () => {
    const now = Date.now();
    if (now - lastFired < 300) return;
    lastFired = now;
    fn();
  };
  return { onClick: trigger, onSelected: trigger };
}

// Steam Enhanced uses named grid areas. Native Steam lays these children out inline.
function patchLabel(label: string) {
  const { SteamUIStore } = globalThis as typeof globalThis & {
    SteamUIStore?: { IsGamepadUIWindowActive?: () => boolean };
  };
  if (SteamUIStore?.IsGamepadUIWindowActive?.()) return label;

  return React.createElement(
    React.Fragment,
    null,
    React.createElement(
      "svg",
      {
        width: 16,
        height: 16,
        viewBox: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        strokeWidth: 1.8,
        strokeLinecap: "round",
        strokeLinejoin: "round",
        "aria-hidden": true,
        style: { gridArea: "icon", verticalAlign: "middle", flexShrink: 0, marginInlineEnd: 6 },
      },
      React.createElement("path", { d: "m3 7 9-4 9 4-9 4-9-4Zm0 5 9 4 9-4M3 17l9 4 9-4" })
    ),
    React.createElement("span", { style: { gridArea: "label" } }, label)
  );
}

// Only a mounted game menu triggers network discovery. Keep the menu usable while it runs.
function DiscoveryItem({
  kit,
  appid,
  callbacks,
}: {
  kit: SteamNativeKit;
  appid: number;
  callbacks: ContextMenuCallbacks;
}) {
  const [report, setReport] = React.useState<Discovery | null | undefined>();
  React.useEffect(() => {
    let active = true;
    callbacks.discover(appid).then(
      (result) => {
        if (active && result.appid === appid) setReport(result);
      },
      () => {
        if (active) setReport(null);
      }
    );
    return () => {
      active = false;
    };
  }, [appid, callbacks]);
  if (report?.detected) {
    return React.createElement(
      kit.MenuItem,
      menuActionProps(() => callbacks.onOpenGameModal(appid)),
      patchLabel("Manage patches…")
    );
  }
  const catalog = callbacks.getGame(appid)?.available_patches ?? [];
  const candidates = [...catalog, ...(report?.patches ?? []).filter(
    (p) => !catalog.some((c) => c.id === p.id || (c.sha256 && c.sha256 === p.sha256))
  )];
  const match = report && candidates.length === 1 ? candidates[0] : undefined;
  if (match && !report?.local_conflict) {
    return React.createElement(
      kit.MenuItem,
      {
        tone: "emphasis",
        ...menuActionProps(() => callbacks.onQuickInstall(appid, match.id)),
      },
      patchLabel(`Install${match.install_rules.python_installer ? " with Python" : ""}: ${match.patch_name} · ${match.publisher}`)
    );
  }
  const label =
    report === undefined
      ? "Finding patches…"
      : catalog.length ||
        report?.local_conflict ||
        report?.portals?.length ||
        report?.patches.length ||
        report?.review.length ||
        report?.vndb?.adult_releases.some((r) => r.is_patch)
      ? "Review patches…"
      : "Patches…";
  return React.createElement(
    kit.MenuItem,
    menuActionProps(() => callbacks.onOpenGameModal(appid)),
    patchLabel(label)
  );
}

function buildMenuEntry(
  kit: SteamNativeKit,
  appid: number,
  callbacks: ContextMenuCallbacks
): React.ReactElement {
  const game = callbacks.getGame(appid);
  const installed = game?.installed_patches ?? [];
  const available = (game?.available_patches ?? []).filter(
    (p) => !installed.some((i) => i.receipt.patch_id === p.id)
  );

  // If Steam's MenuGroup is available and this game already has matched/installed patches,
  // expose instant 1-click actions right inside the right-click / Gear Cog submenu.
  if (kit.MenuGroup && installed.length > 0) {
    const children: React.ReactNode[] = [];

    for (const inst of installed) {
      if (inst.update_available || (!inst.receipt.detected && inst.state !== "healthy")) {
        children.push(
          React.createElement(
            kit.MenuItem,
            {
              key: `pv-upd-${inst.receipt.patch_id}`,
              tone: "positive",
              ...menuActionProps(() => callbacks.onQuickUpdate(appid, inst.receipt.patch_id)),
            },
            patchLabel(
              inst.update_available
                ? `Update: ${inst.receipt.patch_name} (${inst.latest_version || "New"})`
                : `Re-apply: ${inst.receipt.patch_name}`
            )
          )
        );
      }
    }

    for (const patch of available) {
      children.push(
        React.createElement(
          kit.MenuItem,
          {
            key: `pv-inst-${patch.id}`,
            tone: "emphasis",
            ...menuActionProps(() => callbacks.onQuickInstall(appid, patch.id)),
          },
          patchLabel(`Install: ${patch.patch_name}`)
        )
      );
    }

    if (!children.length) {
      const ready = installed.some((i) => i.receipt.installer && i.receipt.files.length > 0 && !i.installer_verified);
      return React.createElement(
        kit.MenuItem,
        {
          key: MENU_KEY,
          ...menuActionProps(() => callbacks.onOpenGameModal(appid)),
        },
        patchLabel(ready ? "Patches · Installer ready…" : "Manage patches…")
      );
    }
    children.unshift(
      React.createElement(
        kit.MenuItem,
        {
          key: "pv-manage",
          ...menuActionProps(() => callbacks.onOpenGameModal(appid)),
        },
        patchLabel("Manage patches…")
      )
    );

    const hasUpdate = installed.some((i) => i.update_available);
    const groupLabel = hasUpdate
      ? "Patches (Update Ready)"
      : installed.some((i) => i.receipt.installer && i.receipt.files.length > 0 && !i.installer_verified)
      ? "Patches (Installer ready)"
      : installed.length > 0
      ? "Patches (Installed)"
      : "Patches (Available)";

    return React.createElement(kit.MenuGroup, { key: MENU_KEY, label: patchLabel(groupLabel) }, children);
  }

  if (game && !installed.length) {
    return React.createElement(DiscoveryItem, { kit, appid, callbacks, key: MENU_KEY + "-" + appid });
  }

  // Fallback / unmatched game: single clean native MenuItem that opens the game's patch modal.
  return React.createElement(
    kit.MenuItem,
    {
      key: MENU_KEY,
      ...menuActionProps(() => callbacks.onOpenGameModal(appid)),
    },
    patchLabel("Patches…")
  );
}

/**
 * Splice PatchVault's native menu item into a Steam LibraryContextMenu items array.
 * Idempotent: removes any existing PatchVault entry before inserting right above Properties.
 */
export function splicePatchVaultMenuItem(
  kit: SteamNativeKit,
  menuItems: any[],
  appid: number,
  callbacks: ContextMenuCallbacks
): boolean {
  if (!Array.isArray(menuItems) || !appid || !kit.MenuItem) return false;
  appid = appid >>> 0;

  const existingIdx = menuItems.findIndex((item: any) => String(item?.key ?? "").startsWith(MENU_KEY));
  if (existingIdx !== -1) {
    menuItems.splice(existingIdx, 1);
  }

  const entry = buildMenuEntry(kit, appid, callbacks);
  // Insert right before Steam's native "Properties..." item (same slot used by SteamGridDB).
  const propsIdx = menuItems.findIndex((item: any) =>
    kit.findInReactTree(
      item,
      (x: any) => typeof x?.onSelected === "function" && x.onSelected.toString().includes("AppProperties")
    )
  );
  const insertIdx = propsIdx !== -1 ? propsIdx : Math.max(0, menuItems.length - 1);
  menuItems.splice(insertIdx, 0, entry);
  return true;
}

/**
 * Patch Steam's native LibraryContextMenu (right-click & Gear Cog ⚙️ menu on any game
 * in both Steam Deck Gaming Mode and Desktop Steam / Big Picture).
 * Returns an `unpatch()` handle to call in `onDismount()`.
 */
export function patchSteamLibraryContextMenu(
  kit: SteamNativeKit,
  callbacks: ContextMenuCallbacks
): { unpatch: () => void } {
  try {
    // Prevent duplicate stacked patches during Millennium HMR reloads.
    const g = globalThis as any;
    if (typeof g.__patchvault_ctx_unpatch === "function") {
      try {
        g.__patchvault_ctx_unpatch();
      } catch {}
      delete g.__patchvault_ctx_unpatch;
    }

    // Current Decky exposes the menu class through its variable resolver.
    // Read the live component props because production React omits _owner.
    const deckMenu = g.DFL?.findVar?.((v: any) =>
      v?.prototype?.AddToNewCollection && v?.prototype?.AddToFavorites && v?.prototype?.BuildManageSubmenu
    );
    if (deckMenu?.prototype?.render) {
      const hook = kit.afterPatch(deckMenu.prototype, "render", function (
        this: { props?: { overview?: { appid?: number } } }, _args, component
      ) {
        const appid = this.props?.overview?.appid;
        const items = component?.props?.children;
        if (appid && Array.isArray(items)) splicePatchVaultMenuItem(kit, items, appid, callbacks);
        return component;
      });
      const unpatch = () => {
        // Decky may dismount the previous instance after the replacement has started.
        if (g.__patchvault_ctx_unpatch !== unpatch) return;
        delete g.__patchvault_ctx_unpatch;
        try {
          hook?.unpatch?.();
        } catch (error) {
          console.warn("PatchVault menu hook already removed", error);
        }
      };
      g.__patchvault_ctx_unpatch = unpatch;
      return { unpatch };
    }

    const mod = kit.findModuleByExport(
      (e: any) => e?.toString && e.toString().includes("().LibraryContextMenu")
    );
    const renderFn = Object.values(mod ?? {}).find(
      (e: any) => typeof e === "function" && e.toString?.().includes("navigator:")
    ) as Function | undefined;
    const LibraryContextMenu = renderFn ? kit.fakeRenderComponent(renderFn)?.type : null;

    if (!LibraryContextMenu?.prototype?.render) {
      console.warn("[PatchVault] LibraryContextMenu not found; context-menu hook skipped");
      return { unpatch: () => {} };
    }

    const activePatches: Array<{ unpatch?: () => void }> = [];
    let innerPatched = false;

    const outer = kit.afterPatch(LibraryContextMenu.prototype, "render", (_args, component) => {
      if (!component) return component;
      const fallbackAppid = extractAppId(kit, component?.props?.children, component?._owner);

      if (!innerPatched) {
        innerPatched = true;
        const inner = kit.afterPatch(component, "type", (_a2, ret) => {
          if (!ret?.type?.prototype) return ret;

          const initialItems = ret.props?.children;
          if (fallbackAppid && isAppContextMenu(kit, initialItems)) {
            splicePatchVaultMenuItem(kit, initialItems, fallbackAppid, callbacks);
          }
          const pRender = kit.afterPatch(ret.type.prototype, "render", (_a3, ret2) => {
            const menuItems = ret2?.props?.children?.[0];
            if (!isAppContextMenu(kit, menuItems)) return ret2;
            const appid = extractAppId(kit, menuItems, ret2?._owner);
            if (appid) {
              splicePatchVaultMenuItem(kit, menuItems, appid, callbacks);
            }
            return ret2;
          });
          if (pRender) activePatches.push(pRender);

          const pUpdate = kit.afterPatch(
            ret.type.prototype,
            "shouldComponentUpdate",
            ([nextProps], shouldUpdate) => {
              const menuItems = nextProps?.children;
              if (!isAppContextMenu(kit, menuItems)) return shouldUpdate;
              const appid = extractAppId(kit, menuItems);
              if (appid && splicePatchVaultMenuItem(kit, menuItems, appid, callbacks)) {
                return true;
              }
              return shouldUpdate;
            }
          );
          if (pUpdate) activePatches.push(pUpdate);

          return ret;
        });
        if (inner) activePatches.push(inner);
      }
      // Steam can supply usable children on the very first render, before the
      // nested menu class has been hooked.
      if (Array.isArray(component?.props?.children) && fallbackAppid) {
        if (isAppContextMenu(kit, component.props.children)) {
          splicePatchVaultMenuItem(kit, component.props.children, fallbackAppid, callbacks);
        }
      }

      return component;
    });
    if (outer) activePatches.push(outer);

    const unpatch = () => {
      for (const p of activePatches) {
        try {
          p.unpatch?.();
        } catch {}
      }
      if (g.__patchvault_ctx_unpatch === unpatch) {
        delete g.__patchvault_ctx_unpatch;
      }
    };
    g.__patchvault_ctx_unpatch = unpatch;
    console.info("[PatchVault] Hooked Steam LibraryContextMenu");

    return { unpatch };
  } catch (err) {
    console.error("[PatchVault] Failed to hook LibraryContextMenu:", err);
    return { unpatch: () => {} };
  }
}

import React from "react";
import type { PatchVaultBridge } from "./bridge";
import { GamePatchModal } from "./NativeGameModal";
import { patchSteamLibraryContextMenu, type SteamNativeKit } from "./steamContextMenu";
import type { Discovery, LibraryScanResult, SteamGame } from "./types";

function errText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/**
 * Shared runtime coordinator for both Decky Loader and Millennium v3:
 * - Maintains an in-memory Steam library cache so right-click / Gear Cog menus open in 0ms.
 * - Hooks Steam's native LibraryContextMenu.
 * - Opens Steam's native ModalRoot per-game dialog on demand.
 */
export class PatchVaultController {
  private pending = new Map<number, Promise<Discovery>>();
  private installing = new Set<number>();

  discover(appid: number, refresh = false): Promise<Discovery> {
    const pending = this.pending.get(appid);
    if (pending) return pending;
    const request = this.bridge.discoverPatches(appid, refresh).finally(() => this.pending.delete(appid));
    this.pending.set(appid, request);
    return request;
  }

  private gamesByAppId = new Map<number, SteamGame>();
  private listeners = new Set<() => void>();
  private unpatchMenu: (() => void) | null = null;

  constructor(
    public readonly bridge: PatchVaultBridge,
    public readonly kit: SteamNativeKit,
    public readonly notify: (title: string, body: string) => void
  ) {}

  start() {
    this.refreshCache().catch((err) => {
      console.error("[PatchVault] Initial library scan failed:", err);
    });
    const hook = patchSteamLibraryContextMenu(this.kit, {
      discover: (appid) => this.discover(appid),
      getGame: (appid) => this.gamesByAppId.get(appid),
      onOpenGameModal: (appid) => this.openGameModal(appid),
      onQuickInstall: (appid, patchId) => {
        this.runQuickInstall(appid, patchId);
      },
      onQuickUpdate: (appid, patchId) => {
        this.runQuickUpdate(appid, patchId);
      },
    });
    this.unpatchMenu = hook.unpatch;
  }

  stop() {
    this.unpatchMenu?.();
    this.unpatchMenu = null;
    this.listeners.clear();
  }

  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private emitChange() {
    for (const fn of this.listeners) {
      try {
        fn();
      } catch {}
    }
  }

  async refreshCache(): Promise<LibraryScanResult> {
    const lib = await this.bridge.scanLibrary();
    this.gamesByAppId.clear();
    for (const g of lib.games) {
      this.gamesByAppId.set(g.appid, g);
    }
    console.info(`[PatchVault] Cached ${lib.games.length} installed Steam games`);
    this.emitChange();
    return lib;
  }

  getCachedGame(appid: number): SteamGame | undefined {
    return this.gamesByAppId.get(appid);
  }

  getCachedGames(): SteamGame[] {
    return Array.from(this.gamesByAppId.values());
  }

  getModalParent(): EventTarget | undefined {
    const g = globalThis as any;
    return (
      g.g_PopupManager?.GetExistingPopup?.("SP Desktop_uid0")?.window ??
      g.g_PopupManager?.GetExistingPopup?.("SP GamepadUI_uid0")?.window ??
      (typeof window !== "undefined" ? window : undefined)
    );
  }

  openGameModal(appid: number) {
    const parentWin = this.getModalParent();
    const title = this.gamesByAppId.get(appid)?.name ?? `App ${appid}`;
    this.kit.showModal(
      React.createElement(GamePatchModal, {
        appid,
        controller: this,
        kit: this.kit,
      }),
      parentWin,
      { strTitle: `${title} — Patches`, bNeverPopOut: true, popupWidth: 600, popupHeight: 490 }
    );
  }

  async runQuickInstall(appid: number, patchId: string) {
    if (this.installing.has(appid)) return;
    this.installing.add(appid);
    const name = this.gamesByAppId.get(appid)?.name ?? `App ${appid}`;
    this.notify("PatchVault", `Installing patch for ${name}…`);
    try {
      const receipt = await this.bridge.installPatch(appid, patchId);
      const hint = receipt.launch_options_hint ? ` Launch option: ${receipt.launch_options_hint}` : "";
      this.notify(
        receipt.installer ? "Installer ready — open Manage Patches" : "Patch Installed",
        `${name}: ${receipt.files.length} file(s).${hint}`
      );
      await this.refreshCache();
    } catch (err) {
      this.notify("Install Failed", errText(err));
    } finally {
      this.installing.delete(appid);
    }
  }

  async runQuickUpdate(appid: number, patchId: string) {
    const name = this.gamesByAppId.get(appid)?.name ?? `App ${appid}`;
    this.notify("PatchVault", `Updating patch for ${name}…`);
    try {
      const receipt = await this.bridge.updatePatch(appid, patchId);
      this.notify(
        receipt.installer ? "Installer updated — Run to apply" : "Patch Updated",
        `${name}: updated to ${receipt.version}`
      );
      await this.refreshCache();
    } catch (err) {
      this.notify("Update Failed", errText(err));
    }
  }
}

/**
 * PatchVault Steam Store / Webview preload hook.
 * On Steam store app pages (`store.steampowered.com/app/<appid>/...`),
 * checks PatchVault's cached catalog and renders a subtle badge if a patch is available.
 */
export default async function main() {
  const match = window.location.pathname.match(/^\/app\/(\d+)/);
  if (!match) return;

  const appid = Number(match[1]);
  try {
    const raw = await backend.pvRpc("list_patches", JSON.stringify({ appid }));
    const parsed = JSON.parse(raw) as {
      ok: boolean;
      result?: { patches?: Array<{ patch_name: string; publisher: string }> };
    };
    const patches = parsed.ok ? parsed.result?.patches ?? [] : [];
    if (patches.length === 0) return;

    const mount = () => {
      const titleEl = document.querySelector(".apphub_AppName");
      if (!titleEl || document.getElementById("patchvault-store-badge")) return;
      const badge = document.createElement("span");
      badge.id = "patchvault-store-badge";
      badge.textContent = `PatchVault: ${patches.length} patch(es) available`;
      badge.style.cssText =
        "margin-left:10px;padding:2px 8px;border-radius:4px;background:#1a9fff;color:#fff;font-size:12px;vertical-align:middle;";
      titleEl.parentElement?.appendChild(badge);
    };

    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", mount);
    } else {
      mount();
    }
  } catch {
    // Non-fatal in webview context
  }
}

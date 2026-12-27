import { useCallback, useEffect, useState } from "react";
import type { PatchVaultController } from "./controller";

export function useDependencies(controller: PatchVaultController) {
  const [missing, setMissing] = useState<string[]>([]);
  const { bridge } = controller;
  const check = useCallback(async () => {
    if (bridge.missingDependencies) setMissing(await bridge.missingDependencies());
  }, [bridge]);

  useEffect(() => {
    const refresh = () => check().catch((error) => controller.notify("PatchVault", String(error)));
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [check, controller]);

  if (!missing.length || !bridge.installDependencies) return null;
  const names = missing.join(" and ");
  return {
    names,
    description: missing.length === 2
      ? "Firefox handles publisher verification. Protontricks runs Windows installers. Both come from Flathub."
      : missing[0] === "Firefox"
      ? "Install Firefox from Flathub for publisher verification."
      : "Install Protontricks from Flathub to run Windows installers.",
    install: async () => {
      try {
        await bridge.installDependencies!();
        controller.notify("PatchVault", names + " installed");
      } finally {
        await check();
      }
    },
  };
}

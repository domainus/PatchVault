import {
  ButtonItem,
  DialogBody,
  DialogBodyText,
  DialogButton,
  DialogButtonPrimary,
  DialogControlsSection,
  DialogControlsSectionHeader,
  DialogHeader,
  DropdownItem,
  Field,
  Focusable,
  MenuGroup,
  MenuItem,
  ModalRoot,
  PanelSection,
  PanelSectionRow,
  TextField,
  ToggleField,
  afterPatch,
  definePlugin,
  fakeRenderComponent,
  findInReactTree,
  findInTree,
  findModuleByExport,
  showModal,
  toaster,
} from "millennium";
import { useEffect, useState } from "react";
import { PatchVaultController } from "../../../packages/shared/src/controller";
import { NativeSettingsPanel } from "../../../packages/shared/src/NativeSettingsView";
import type { SteamNativeKit } from "../../../packages/shared/src/steamContextMenu";
import { millenniumBridge } from "./bridge";

const millenniumKit: SteamNativeKit = {
  afterPatch,
  findModuleByExport,
  fakeRenderComponent,
  findInTree,
  findInReactTree,
  MenuGroup,
  MenuItem,
  showModal,
  ModalRoot,
  DialogHeader,
  DialogBody,
  DialogBodyText,
  DialogControlsSection,
  DialogControlsSectionHeader,
  DialogButton,
  DialogButtonPrimary,
  PanelSection,
  PanelSectionRow,
  Field,
  ButtonItem,
  TextField,
  DropdownItem,
  ToggleField,
  Focusable,
};

function notify(title: string, body: string) {
  try {
    toaster.toast({ title, body });
  } catch {
    console.log(`[PatchVault] ${title}: ${body}`);
  }
}

const PluginIcon = () => {
  const [svg, setSvg] = useState<string>("");

  useEffect(() => {
    backend.pvGetIconSvg().then(setSvg).catch(() => {});
  }, []);

  return (
    <div
      style={{ width: "16px", height: "16px", display: "inline-flex", alignItems: "center" }}
      dangerouslySetInnerHTML={{ __html: svg }}
    />
  );
};

export default definePlugin(() => {
  const controller = new PatchVaultController(millenniumBridge, millenniumKit, notify);
  controller.start();

  return {
    titleView: <div>PatchVault</div>,
    icon: <PluginIcon />,
    content: <NativeSettingsPanel controller={controller} kit={millenniumKit} compact={false} />,
    onDismount() {
      controller.stop();
    },
  };
});

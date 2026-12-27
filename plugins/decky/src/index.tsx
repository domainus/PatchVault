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
  fakeRenderComponent,
  findInReactTree,
  findInTree,
  findModuleByExport,
  showModal,
  staticClasses,
} from "@decky/ui";
import { definePlugin, toaster } from "@decky/api";
import { FaShieldAlt } from "react-icons/fa";
import { PatchVaultController } from "../../../packages/shared/src/controller";
import { NativeSettingsPanel } from "../../../packages/shared/src/NativeSettingsView";
import type { SteamNativeKit } from "../../../packages/shared/src/steamContextMenu";
import { deckyBridge } from "./bridge";

const deckyKit: SteamNativeKit = {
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
  toaster.toast({ title, body });
}

export default definePlugin(() => {
  const controller = new PatchVaultController(deckyBridge, deckyKit, notify);
  controller.start();

  return {
    name: "PatchVault",
    titleView: <div className={staticClasses.Title}>PatchVault</div>,
    content: <NativeSettingsPanel controller={controller} kit={deckyKit} compact={true} />,
    icon: <FaShieldAlt />,
    onDismount() {
      controller.stop();
    },
  };
});

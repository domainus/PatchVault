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
} from "@decky/ui";
import { addEventListener, definePlugin, removeEventListener, toaster } from "@decky/api";
import { FaShieldAlt } from "react-icons/fa";
import { PatchVaultController } from "../../../packages/shared/src/controller";
import { NativeSettingsPanel } from "../../../packages/shared/src/NativeSettingsView";
import type { SteamNativeKit } from "../../../packages/shared/src/steamContextMenu";
import { PluginTitle, PluginUpdater, startUpdates } from "./PluginUpdater";
import { FirefoxWelcome } from "./FirefoxWelcome";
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
  const stopUpdates = startUpdates();

  let modal: ReturnType<typeof showModal> | undefined;
  let activeSession: string | undefined;
  const closeWelcome = (session: string) => {
    if (session !== activeSession) return;
    activeSession = undefined;
    modal?.Close();
    modal = undefined;
  };
  const browser = (session: string, text: string) => {
    modal?.Close();
    activeSession = session;
    modal = showModal(<FirefoxWelcome session={session} text={text} dismiss={() => closeWelcome(session)} />);
  };
  addEventListener("firefox_welcome", browser);
  addEventListener("firefox_closed", closeWelcome);

  return {
    name: "PatchVault",
    titleView: <PluginTitle />,
    content: <><PluginUpdater /><NativeSettingsPanel controller={controller} kit={deckyKit} compact={true} /></>,
    icon: <FaShieldAlt />,
    onDismount() {
      removeEventListener("firefox_welcome", browser);
      removeEventListener("firefox_closed", closeWelcome);
      modal?.Close();
      stopUpdates();
      controller.stop();
    },
  };
});

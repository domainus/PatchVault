import { useState } from "react";
import { callable } from "@decky/api";
import { DialogButton, DialogBody, DialogHeader, Focusable, ModalRoot } from "@decky/ui";

const choose = callable<[string, string], boolean>("firefox_choice");

export function FirefoxWelcome({ session, text, dismiss }: {
  session: string; text: string; dismiss: () => void;
}) {
  const [confirm, setConfirm] = useState(false);
  const answer = async (choice: string) => {
    await choose(session, choice);
    dismiss();
  };
  return (
    <ModalRoot bDisableBackgroundDismiss onCancel={() => confirm ? setConfirm(false) : answer("cancel")}>
      <DialogHeader>Firefox setup</DialogHeader>
      <DialogBody>
        <p>{text}</p>
        <Focusable flow-children="vertical" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {confirm ? <>
            <DialogButton onClick={() => setConfirm(false)}>Go back</DialogButton>
            <DialogButton onClick={() => answer("continue")}>Agree and continue in Firefox</DialogButton>
          </> : <>
            <DialogButton onClick={() => answer("review")}>Review terms and data settings in Firefox</DialogButton>
            <DialogButton onClick={() => setConfirm(true)}>Continue…</DialogButton>
            <DialogButton onClick={() => answer("cancel")}>Cancel</DialogButton>
          </>}
        </Focusable>
      </DialogBody>
    </ModalRoot>
  );
}

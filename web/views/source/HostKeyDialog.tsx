import { Button } from "@mantine/core";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { trustHostKey, type Remote } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog, Facts } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useState, type JSX } from "react";
import { hostKeyBody, remoteTitle, type HostKeyPrompt } from "./browse-model.ts";
import { useWords } from "./words.ts";

type DialogProps = { remote: Remote; prompt: HostKeyPrompt; off: boolean; close(): void; trusted(): void };

function hostKeyFacts(
  remote: Remote,
  prompt: HostKeyPrompt,
  t: ReturnType<typeof useText>,
): [string, string][] {
  const items: [string, string][] = [[t("browse.host_key_server"), remoteTitle(remote)]];
  if (prompt.kind !== "") items.push([t("browse.host_key_kind"), prompt.kind]);
  if (prompt.previous !== "") items.push([t("browse.host_key_previous"), prompt.previous]);
  items.push([t("browse.host_key_new"), prompt.fingerprint]);
  return items;
}

/** Confirmation dialog for trusting an SFTP server's host key. Nothing is trusted until Trust is clicked. */
export function HostKeyDialog(p: DialogProps): JSX.Element {
  const t = useText();
  const words = useWords();
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const off = p.off || busy;

  async function trust(): Promise<void> {
    setBusy(true);
    setProblem("");
    const done = await trustHostKey(p.remote.id, hostKeyBody(p.prompt));
    setBusy(false);
    if (done.kind !== "failed") return p.trusted();
    setProblem(t("browse.failed", words(done.code, done.values ?? {})));
  }

  return (
    <Dialog
      title={t("browse.host_key_title")}
      onClose={p.close}
      footer={
        <>
          <Button data-autofocus variant="default" disabled={busy} onClick={p.close}>{t("browse.cancel")}</Button>
          <Button color="var(--bad)" disabled={off} onClick={() => void trust()}>{t("browse.host_key_trust")}</Button>
        </>
      }
    >
      <p>{t(p.prompt.previous === "" ? "browse.host_key_new_warning" : "browse.host_key_warning")}</p>
      <Facts items={hostKeyFacts(p.remote, p.prompt, t)} />
      {problem !== "" && <p className="browse-problem" role="alert">{problem}</p>}
    </Dialog>
  );
}

type RefusalProps = { remote: Remote; prompt: HostKeyPrompt; off: boolean; retry(): void };

/** Refusal panel for sftp.host_key: shows old and new fingerprints with a warning, Retry, and Trust dialog trigger. */
export function HostKeyRefusal(p: RefusalProps): JSX.Element {
  const t = useText();
  const [open, setOpen] = useState(false);
  const found = useWords()("sftp.host_key", {
    fingerprint: p.prompt.fingerprint,
    kind: p.prompt.kind,
    previous: p.prompt.previous,
  });
  const text = p.prompt.previous === ""
    ? t("browse.host_key_unknown_text", { fingerprint: p.prompt.fingerprint })
    : found.text;
  return (
    <>
      <Message
        tone="bad"
        icon={<Glyph name="warn" size={44} />}
        title={found.title}
        actions={
          <>
            <Button variant="default" onClick={p.retry}>{t("list.retry")}</Button>
            <Button color="var(--bad)" disabled={p.off} onClick={() => setOpen(true)}>{t("browse.host_key_review")}</Button>
          </>
        }
      >
        {text}
      </Message>
      {open && (
        <HostKeyDialog
          remote={p.remote}
          prompt={p.prompt}
          off={p.off}
          close={() => setOpen(false)}
          trusted={() => { setOpen(false); p.retry(); }}
        />
      )}
    </>
  );
}

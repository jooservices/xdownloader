import { Button, NumberInput, PasswordInput, Select, TextInput } from "@mantine/core";
import { createCredential, createRemote, deleteRemote, updateRemote, type Remote, type Saved } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { useState, type JSX } from "react";
import { PORTS, PROTOCOLS, formOf, formReady, remoteBody, type Form } from "./browse-model.ts";
import { useWords } from "./words.ts";

type Props = { remote: Remote | undefined; off: boolean; close(): void; saved(): void };

async function save(remote: Remote | undefined, form: Form): Promise<Saved> {
  let credential = remote?.credential ?? null;
  if (form.password !== "") {
    const made = await createCredential(form.host.trim(), form.user.trim(), form.password);
    if ("code" in made) return { kind: "failed", code: made.code, values: made.values };
    credential = made.id;
  }
  const body = remoteBody(form, credential);
  return remote === undefined ? createRemote(body) : updateRemote(remote.id, body);
}

function S3Fields(p: { form: Form; off: boolean; set<K extends keyof Form>(key: K, value: Form[K]): void }): JSX.Element {
  const t = useText();
  return (
    <>
      <TextInput label={t("browse.bucket")} value={p.form.bucket} disabled={p.off} onChange={(event) => p.set("bucket", event.currentTarget.value)} />
      <TextInput label={t("browse.region")} value={p.form.region} disabled={p.off} onChange={(event) => p.set("region", event.currentTarget.value)} />
    </>
  );
}

/** Add connection is POST /remotes and Edit is PATCH /remotes/{id}. The password goes to /credentials; the remote keeps only its id. */
export function RemoteForm(p: Props): JSX.Element {
  const t = useText();
  const words = useWords();
  const [form, setForm] = useState(() => formOf(p.remote));
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const off = p.off || busy;
  const set = <K extends keyof Form>(key: K, value: Form[K]): void => setForm((old) => ({ ...old, [key]: value }));

  async function run(work: () => Promise<Saved>): Promise<void> {
    setBusy(true);
    const done = await work();
    setBusy(false);
    if (done.kind !== "failed") return p.saved();
    setProblem(t("browse.failed", words(done.code, done.values ?? {})));
  }

  const remove = p.remote === undefined ? null : p.remote.id;
  return (
    <Dialog title={p.remote === undefined ? t("browse.form_add") : t("browse.form_edit")} onClose={p.close}>
      <Select data-autofocus label={t("browse.type")} allowDeselect={false} data={PROTOCOLS.map((value) => ({ value, label: value.toUpperCase() }))} value={form.protocol} disabled={off} onChange={(value) => value !== null && setForm((old) => ({ ...old, protocol: value as Form["protocol"], port: PORTS[value as Form["protocol"]] }))} />
      <TextInput label={t("browse.name")} value={form.name} disabled={off} onChange={(event) => set("name", event.currentTarget.value)} />
      <TextInput label={t("browse.host")} value={form.host} disabled={off} onChange={(event) => set("host", event.currentTarget.value)} />
      <NumberInput label={t("browse.port")} min={1} max={65535} allowDecimal={false} value={form.port} disabled={off} onChange={(value) => set("port", Number(value))} />
      {form.protocol === "s3" && <S3Fields form={form} off={off} set={set} />}
      <TextInput label={t("browse.user")} value={form.user} disabled={off} onChange={(event) => set("user", event.currentTarget.value)} />
      <PasswordInput label={t("browse.password")} autoComplete="new-password" description={p.remote?.credential ? t("browse.password_keep") : undefined} value={form.password} disabled={off} onChange={(event) => set("password", event.currentTarget.value)} />
      <TextInput label={t("browse.start_path")} value={form.path} disabled={off} onChange={(event) => set("path", event.currentTarget.value)} />
      {problem !== "" && <p className="browse-problem" role="alert">{problem}</p>}
      <div className="browse-form-foot">
        <Button variant="default" disabled={busy} onClick={p.close}>{t("browse.cancel")}</Button>
        <Button disabled={off || !formReady(form)} onClick={() => void run(() => save(p.remote, form))}>{t("browse.save")}</Button>
      </div>
      {remove !== null && (
        <div className="browse-delete">
          <p>{t("browse.delete_hint")}</p>
          <Button variant="default" className="browse-delete-button" disabled={off} onClick={() => void run(() => deleteRemote(remove))}>{t("browse.delete")}</Button>
        </div>
      )}
    </Dialog>
  );
}

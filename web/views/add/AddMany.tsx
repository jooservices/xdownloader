import { Button, Switch, Tabs, Textarea, TextInput } from "@mantine/core";
import { IconFileImport } from "@tabler/icons-react";
import { useEffect, useMemo, useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { addBatch, checkLinks, createBatchGroup, probeBatch, useAdd, useConnection, useRoots, type BatchProbe, type NewDownload } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { Lost } from "./AddOne.tsx";
import { nameFromPattern, parseBatchText, type BatchLink } from "./add-many-model.ts";
import "./AddMany.css";

const LIST = "/downloads";
const SAMPLE_LINKS = "https://nodejs.org/dist/v24.11.0/node-v24.11.0-x64.msi\nhttps://get.videolan.org/vlc/3.0.21/win64/vlc-3.0.21-win64.exe";

type Issue = { line: number; code: string };

function FileTab(p: { off: boolean; failed: boolean; read(file: File | undefined): void }) {
  const t = useText();
  return (
    <label className="add-many-file">
      <IconFileImport size={30} stroke={1.4} aria-hidden="true" />
      <span className="strong">{t("add.many_file_pick")}</span>
      <span className="quiet">{t("add.many_file_hint")}</span>
      <input
        aria-label={t("add.many_file_pick")}
        accept=".txt,.csv,text/plain,text/csv"
        disabled={p.off}
        type="file"
        onChange={(event) => p.read(event.currentTarget.files?.[0])}
      />
      {p.failed && <span role="alert">{t("add.many_file_failed")}</span>}
    </label>
  );
}

function ListPanel(p: {
  text: string;
  off: boolean;
  sample: boolean;
  parsed: ReturnType<typeof parseBatchText>;
  available: number;
  duplicateLines: number[];
  setText(value: string): void;
}) {
  const t = useText();
  const invalid = p.parsed.invalid.length === 0 ? undefined : t("add.many_invalid", { lines: p.parsed.invalid.join(", ") });
  const duplicate = p.duplicateLines.length === 0 ? undefined : t("add.many_duplicates", { lines: p.duplicateLines.join(", ") });
  const summary = <span className="add-many-summary">{t("add.many_count", { valid: p.available, duplicates: p.duplicateLines.length })}</span>;
  return (
    <Textarea
      data-autofocus={!p.sample ? true : undefined}
      autosize
      minRows={5}
      maxRows={9}
      label={t("add.many_line_label")}
      description={<span>{summary}{invalid && <span className="add-many-inline-error"> · {invalid}</span>}{duplicate && <span> · {duplicate}</span>}{p.parsed.tooMany && <span className="add-many-inline-error"> · {t("add.many_too_many")}</span>}</span>}
      inputWrapperOrder={["label", "input", "description"]}
      value={p.text}
      disabled={p.off}
      onChange={(event) => p.setText(event.currentTarget.value)}
    />
  );
}

function patternNotice(parsed: ReturnType<typeof parseBatchText>, t: ReturnType<typeof useText>): string | undefined {
  if (parsed.tooMany) return t("add.many_too_many");
  if (parsed.invalid.length > 0) return t("add.many_invalid", { lines: parsed.invalid.join(", ") });
  return undefined;
}

function PatternPanel(p: { pattern: string; off: boolean; parsed: ReturnType<typeof parseBatchText>; setPattern(value: string): void }) {
  const t = useText();
  const count = p.parsed.links.length;
  const notice = patternNotice(p.parsed, t);
  return (
    <div className="add-many-stack">
      <TextInput
        label={t("add.many_pattern_label")}
        description={t("add.many_pattern_hint")}
        value={p.pattern}
        disabled={p.off}
        onChange={(event) => p.setPattern(event.currentTarget.value)}
      />
      {count > 0 && (
        <pre className="add-many-preview" tabIndex={0} aria-label={t("add.many_pattern")}>{[p.parsed.links[0]?.url, p.parsed.links[1]?.url ?? "…", p.parsed.links.at(-1)?.url].filter((value): value is string => value !== undefined).join("\n")}</pre>
      )}
      <p className="quiet num add-many-total">
        {t("add.many_pattern_count", { count })}
        {notice !== undefined && <span className="add-many-inline-error"> · {notice}</span>}
      </p>
    </div>
  );
}

function InputTabs(p: {
  mode: string;
  text: string;
  pattern: string;
  parsed: ReturnType<typeof parseBatchText>;
  off: boolean;
  sample: boolean;
  failed: boolean;
  duplicateLines: number[];
  available: number;
  setMode(value: string): void;
  setText(value: string): void;
  setPattern(value: string): void;
  read(file: File | undefined): void;
}) {
  const t = useText();
  return (
    <Tabs value={p.mode} onChange={(value) => p.setMode(value as string)} keepMounted>
      <Tabs.List mb="md">
        <Tabs.Tab value="list" disabled={p.off}>{t("add.many_list")}</Tabs.Tab>
        <Tabs.Tab value="pattern" disabled={p.off}>{t("add.many_pattern")}</Tabs.Tab>
        <Tabs.Tab value="file" disabled={p.off}>{t("add.many_file")}</Tabs.Tab>
      </Tabs.List>
      <Tabs.Panel value="list">
        <ListPanel text={p.text} off={p.off} sample={p.sample} parsed={p.parsed} available={p.available} duplicateLines={p.duplicateLines} setText={p.setText} />
      </Tabs.Panel>
      <Tabs.Panel value="pattern">
        <PatternPanel pattern={p.pattern} off={p.off} parsed={p.parsed} setPattern={p.setPattern} />
      </Tabs.Panel>
      <Tabs.Panel value="file"><FileTab off={p.off} failed={p.failed} read={p.read} /></Tabs.Panel>
    </Tabs>
  );
}

function sourceName(link: BatchLink | undefined): string {
  if (link === undefined) return "";
  return new URL(link.url).hostname;
}

function lineOf(index: number, links: BatchLink[]): number {
  return links[index]?.line ?? index + 1;
}

function failuresOf(results: { ok: boolean; problem: { code: string } | null }[], links: BatchLink[]): Issue[] {
  return results.flatMap((result, index) => result.ok ? [] : [{ line: lineOf(index, links), code: result.problem?.code ?? "operation.failed" }]);
}

function FailureList(p: { code: string | undefined; issues: Issue[] }) {
  const t = useText();
  if (p.code === undefined && p.issues.length === 0) return null;
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={p.issues.length > 0 ? t("add.many_failed_title") : t("add.failed_title")}>
      {p.code !== undefined ? t("add.failed", { code: p.code }) : p.issues.map((item) => <span className="add-many-failure" key={`${item.line}:${item.code}`}>{t("add.many_failed", item)}</span>)}
    </Message>
  );
}

function Footer(p: { count: number; all: boolean; off: boolean; sending: boolean; add(): void }) {
  const t = useText();
  const label = p.all ? t("add.many_add_all") : t("add.many_added", { count: p.count });
  return <Button disabled={p.off || p.sending || p.count === 0} loading={p.sending} onClick={p.add}>{label}</Button>;
}

/** V23: enter a pasted list, a numbered pattern, or a browser-read text file at /downloads/add/many. */
export function AddMany(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const search = useSearchParams()[0];
  const sample = search.get("sample") === "1";
  const prefill = search.get("link") ?? "";
  const [mode, setMode] = useState("list");
  const [text, setText] = useState(sample ? SAMPLE_LINKS : prefill);
  const [pattern, setPattern] = useState("https://example.org/anh/img[001-100].jpg");
  const [namePattern, setNamePattern] = useState(sample ? "anh-{số}" : "");
  const [grouping, setGrouping] = useState(true);
  const [liveCheck, setLiveCheck] = useState(true);
  const [groupId, setGroupId] = useState<string>();
  const [fileFailed, setFileFailed] = useState(false);
  const [failed, setFailed] = useState<string>();
  const [issues, setIssues] = useState<Issue[]>([]);
  const [accepted, setAccepted] = useState<ReadonlySet<string>>(() => new Set());
  const [probes, setProbes] = useState<BatchProbe[]>([]);
  const [sending, setSending] = useState(false);
  const [key] = useState(() => crypto.randomUUID());
  const roots = useRoots().filter((root) => root.writable);
  const root = roots.find((item) => item.default) ?? roots[0];
  const connection = useConnection();
  const off = connection.state !== "open";
  const parsed = useMemo(() => parseBatchText(mode === "pattern" ? pattern : text), [mode, pattern, text]);
  const duplicateResults = probes.filter((result) => result.state === "ready" && (result.probe.duplicate_of !== null || result.probe.exists));
  const duplicateUrls = new Set(duplicateResults.flatMap((result) => parsed.links.some((item) => item.url === result.url) ? [result.url] : []));
  const duplicateLines = [...new Set([...parsed.duplicates, ...duplicateResults.flatMap((result) => {
    const line = parsed.links.find((item) => item.url === result.url)?.line;
    return line === undefined ? [] : [line];
  })])].sort((a, b) => a - b);
  const pending = parsed.links.filter((item) => !accepted.has(item.url) && !duplicateUrls.has(item.url));
  const all = parsed.invalid.length === 0 && parsed.duplicates.length === 0 && duplicateUrls.size === 0 && !parsed.tooMany;
  const add = useAdd();
  const groupName = sourceName(pending[0]) || t("add.many_group_name");

  useEffect(() => {
    if (sample || off || parsed.links.length === 0) {
      setProbes([]);
      return undefined;
    }
    let active = true;
    const timer = setTimeout(() => {
      void probeBatch(parsed.links.map((item) => item.url)).then((result) => active && setProbes(result));
    }, 400);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [off, parsed.links, sample]);

  async function readFile(file: File | undefined) {
    setFileFailed(false);
    if (file === undefined) return;
    try {
      setText(await file.text());
      setMode("list");
    } catch {
      setFileFailed(true);
    }
  }

  function draft(item: BatchLink, group?: string): NewDownload {
    const name = nameFromPattern(namePattern, parsed.links.indexOf(item));
    const download: NewDownload = { url: item.url };
    const probed = probes.find((result) => result.url === item.url);
    if (probed?.state === "ready") download.draft = probed.probe.draft;
    if (group !== undefined) download.group = group;
    if (root !== undefined && name !== undefined) download.target = { root: root.id, folder: "", name };
    return download;
  }

  async function checkedLinks(items: BatchLink[]): Promise<{ links: BatchLink[]; dead: Issue[] } | undefined> {
    if (!liveCheck) return { links: items, dead: [] };
    const result = await checkLinks(items.map((item) => item.url));
    if (result.kind === "failed") {
      setFailed(result.code);
      return undefined;
    }
    const state = new Map(result.links.map((link) => [link.link, link]));
    const dead = items.flatMap((item) => state.get(item.url)?.alive === false ? [{ line: item.line, code: state.get(item.url)?.code ?? "source.unreachable" }] : []);
    return { links: items.filter((item) => state.get(item.url)?.alive !== false), dead };
  }

  async function groupForBatch(): Promise<string | undefined> {
    if (groupId !== undefined) return groupId;
    const made = await createBatchGroup(groupName);
    if (made.kind === "failed") {
      setFailed(made.code);
      return undefined;
    }
    setGroupId(made.group.id);
    return made.group.id;
  }

  function recordOperation(result: Awaited<ReturnType<typeof addBatch>>, items: BatchLink[], dead: Issue[]) {
    if (result.kind === "failed") {
      setFailed(result.code);
      return;
    }
    const errors = failuresOf(result.operation.results, items);
    const good = items.filter((_, index) => result.operation.results[index]?.ok !== false);
    setAccepted((current) => new Set([...current, ...good.map((item) => item.url)]));
    setIssues([...dead, ...errors]);
    if (errors.length === 0 && dead.length === 0) void navigate(LIST);
  }

  async function addByOperation(items: BatchLink[], dead: Issue[], group?: string) {
    const links = items.map((item) => draft(item, group));
    recordOperation(await addBatch(links), items, dead);
  }

  async function addGrouped(items: BatchLink[], dead: Issue[]) {
    const group = await groupForBatch();
    if (group !== undefined) await addByOperation(items, dead, group);
  }

  async function addUngrouped(items: BatchLink[], dead: Issue[]) {
    if (items.length !== 1) {
      await addByOperation(items, dead);
      return;
    }
    const item = items[0] as BatchLink;
    const made = await add(draft(item), key);
    if (made.kind === "failed") setFailed(made.code);
    else {
      setAccepted((current) => new Set([...current, item.url]));
      if (dead.length === 0) void navigate(LIST);
    }
  }

  async function addAll() {
    setSending(true);
    setFailed(undefined);
    setIssues([]);
    try {
      const check = await checkedLinks(pending);
      if (check === undefined) return;
      setIssues(check.dead);
      if (check.links.length === 0) return;
      if (grouping) {
        await addGrouped(check.links, check.dead);
      } else {
        await addUngrouped(check.links, check.dead);
      }
    } finally {
      setSending(false);
    }
  }

  const close = () => void navigate(LIST);
  return (
    <Dialog title={t("add.many_title")} size={680} onClose={close} footer={<Footer count={pending.length} all={all} off={off} sending={sending} add={() => void addAll()} />}>
      {off && <Lost />}
      <FailureList code={failed} issues={issues} />
      <InputTabs
        mode={mode}
        text={text}
        pattern={pattern}
        parsed={parsed}
        off={off}
        sample={sample}
        failed={fileFailed}
        duplicateLines={duplicateLines}
        available={parsed.links.length - duplicateUrls.size}
        setMode={setMode}
        setText={setText}
        setPattern={setPattern}
        read={(file) => void readFile(file)}
      />
      <div className="add-many-settings">
        <Switch
          aria-label={t("add.many_group")}
          label={<span className="add-many-switch-copy"><span>{t("add.many_group")}</span><span className="add-many-switch-hint">{t("add.many_group_hint")}</span></span>}
          labelPosition="left"
          classNames={{ root: "add-many-switch", track: "add-many-switch-track", label: "add-many-switch-label" }}
          checked={grouping}
          disabled={off}
          onChange={(event) => setGrouping(event.currentTarget.checked)}
        />
        <div className="add-many-name">
          <label htmlFor="add-many-name">{t("add.many_name")}</label>
          <TextInput id="add-many-name" aria-label={t("add.many_name")} placeholder={t("add.many_name_placeholder")} value={namePattern} disabled={off} onChange={(event) => setNamePattern(event.currentTarget.value)} />
        </div>
        <Switch aria-label={t("add.many_live")} label={t("add.many_live")} labelPosition="left" classNames={{ root: "add-many-switch", track: "add-many-switch-track", label: "add-many-switch-label" }} checked={liveCheck} disabled={off} onChange={(event) => setLiveCheck(event.currentTarget.checked)} />
      </div>
    </Dialog>
  );
}

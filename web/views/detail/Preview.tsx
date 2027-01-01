import { Button, Checkbox } from "@mantine/core";
import { useEffect, useState, type JSX } from "react";
import { downloadContentUrl, useCapabilities, useConnection, useDownload, useDownloadFiles } from "@xdownloader/data";
import { useLanguage, useText } from "@xdownloader/design/i18n";
import { describeError } from "@xdownloader/design/errors";
import { Message } from "@xdownloader/design/Message";
import { Panel } from "@xdownloader/design/kit";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { archiveFiles, archiveRows, fileSize, previewFile, selectedCount, selectedSize } from "./preview-model.ts";
import "./Preview.css";

const COPY = {
  vi: {
    hint: "Xem được khi chưa tải xong. App tải phần đầu trước.",
    archive: "Bên trong file nén",
    archiveHint: "Chọn file cần, app chỉ tải phần đó.",
    all: "Chọn tất cả",
    tree: "File trong gói nén",
    submit: "Tải file đã chọn",
    retry: "Thử lại",
    loading: "Đang tải file trong gói nén",
    unavailable: "Không xem trước được",
  },
  en: {
    hint: "Works before the file is complete. The app fetches the beginning first.",
    archive: "Inside the archive",
    archiveHint: "Choose files and only those parts are downloaded.",
    all: "Select all",
    tree: "Files in the archive",
    submit: "Download chosen files",
    retry: "Try again",
    loading: "Loading files in the archive",
    unavailable: "This file cannot be previewed",
  },
} as const;

function Lost(p: { retry(): void }) {
  const t = useText();
  return (
    <Message
      tone="bad"
      icon={<Glyph name="cloud_off" size={44} />}
      title={t("list.offline_title")}
      actions={<Button onClick={p.retry}>{t("list.reconnect")}</Button>}
    >
      {t("log.offline_text")}
    </Message>
  );
}

function Failure(p: { code: string; retry(): void; button: string }) {
  const t = useText();
  const words = describeError(p.code, {});
  return (
    <Message
      tone="bad"
      icon={<Glyph name="warn" size={36} />}
      title={t(words.entry.title, words.values)}
      actions={<Button onClick={p.retry}>{p.button}</Button>}
    >
      {t(words.entry.text, words.values)}
    </Message>
  );
}

function PreviewMedia(p: { id: string; entries: ReturnType<typeof archiveFiles>; download: ReturnType<typeof useDownload>; unavailable: string }) {
  const media = previewFile(p.download, p.entries);
  const src = downloadContentUrl(p.id, media.path);
  if (media.type === "video") return <video className="preview-media" controls preload="metadata" playsInline aria-label={media.name} src={src} />;
  if (media.type === "audio") return <audio className="preview-audio" controls preload="metadata" aria-label={media.name} src={src} />;
  if (media.type === "image") return <img className="preview-media" alt={media.name} src={src} />;
  return <div className="preview-unavailable">{p.unavailable}</div>;
}

function Archive(p: {
  id: string;
  entries: ReturnType<typeof archiveFiles>;
  choose(paths: string[], selected: boolean): Promise<boolean>;
  pending: boolean;
  enabled: boolean;
  lang: "vi" | "en";
  copy: (typeof COPY)["vi"] | (typeof COPY)["en"];
}) {
  const [draft, setDraft] = useState(() => new Set(p.entries.filter((entry) => entry.selected).map((entry) => entry.path)));
  useEffect(() => {
    setDraft(new Set(p.entries.filter((entry) => entry.selected).map((entry) => entry.path)));
  }, [p.entries]);
  const selected = draft;
  const rows = archiveRows(p.entries, selected);
  const leaves = archiveFiles(p.entries);
  const count = selectedCount(p.entries, selected);
  const all = count === leaves.length && leaves.length > 0;
  const indeterminate = count > 0 && !all;
  const setPaths = (paths: string[], value: boolean) => {
    setDraft((current) => {
      const next = new Set(current);
      paths.forEach((path) => (value ? next.add(path) : next.delete(path)));
      return next;
    });
  };
  async function submit() {
    const groups = [true, false].map((value) => ({ value, paths: leaves.filter((entry) => selected.has(entry.path) === value && entry.selected !== value).map((entry) => entry.path) }));
    for (const group of groups) {
      if (group.paths.length > 0 && !(await p.choose(group.paths, group.value))) return;
    }
  }
  return (
    <Panel
      title={p.copy.archive}
      hint={p.copy.archiveHint}
      actions={p.enabled && (
        <div className="preview-submit">
          <Button disabled={p.pending || count === 0} onClick={() => void submit()}>
            {p.copy.submit}
          </Button>
          <span className="preview-total num" aria-live="polite">{selectedSize(p.entries, selected, p.lang)}</span>
        </div>
      )}
    >
      <div className="preview-archive" role="group" aria-label={p.copy.tree}>
        <div className="preview-row preview-select-all">
          <Checkbox
            label={p.copy.all}
            checked={all}
            indeterminate={indeterminate}
            disabled={!p.enabled || p.pending || leaves.length === 0}
            onChange={() => setPaths(leaves.map((entry) => entry.path), !all)}
          />
          <span className="preview-count num" aria-live="polite">{count} / {leaves.length}</span>
        </div>
        <div className="preview-rows">
          {rows.map((row) => (
            <div className="preview-row" key={row.path} style={{ paddingInlineStart: `${12 + row.depth * 22}px` }}>
              <Checkbox
                label={row.name}
                checked={row.selected}
                indeterminate={row.indeterminate}
                disabled={!p.enabled || p.pending}
                onChange={() => setPaths(row.paths, !row.selected || row.indeterminate)}
              />
              <span className="preview-size num">{fileSize(row.size, p.lang)}</span>
            </div>
          ))}
        </div>
      </div>
    </Panel>
  );
}

function ArchiveError(p: { code: string; retry(): void; copy: (typeof COPY)["vi"] | (typeof COPY)["en"] }) {
  return <Failure code={p.code} retry={p.retry} button={p.copy.retry} />;
}

function CurrentError(p: { code: string; retry(): void; copy: (typeof COPY)["vi"] | (typeof COPY)["en"] }) {
  return p.code ? <ArchiveError code={p.code} retry={p.retry} copy={p.copy} /> : null;
}

/** The preview tab of one download, including the optional archive file picker. */
export function Preview(p: { id: string }): JSX.Element {
  const t = useText();
  const lang = useLanguage();
  const copy = COPY[lang];
  const { state, retry } = useConnection();
  const download = useDownload(p.id);
  const capabilities = useCapabilities();
  const files = useDownloadFiles(p.id, state, state === "open");
  const enabled = capabilities?.capabilities.includes("files.partial") === true;
  const ready = files.status === "ready" && download !== undefined && capabilities !== undefined;
  if (state !== "open") return <Lost retry={retry} />;
  if (files.status === "loading") {
    return <div className="preview-loading" role="status" aria-label={copy.loading}><span /><span /><span /></div>;
  }
  if (files.status === "failed") return <ArchiveError code={files.code} retry={files.reload} copy={copy} />;
  return (
    <div className="preview-view" data-preview-ready={ready ? "true" : undefined}>
      <CurrentError code={files.code} retry={files.reload} copy={copy} />
      <Panel title={t("detail.tab.preview")} hint={copy.hint}>
        <PreviewMedia id={p.id} entries={files.entries} download={download} unavailable={copy.unavailable} />
      </Panel>
      {download?.kind === "archive" && (
        <Archive id={p.id} entries={files.entries} choose={files.choose} pending={files.pending} enabled={enabled} lang={lang} copy={copy} />
      )}
    </div>
  );
}

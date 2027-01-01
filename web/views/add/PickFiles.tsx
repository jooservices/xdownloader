import { Button, Checkbox, Select, TextInput } from "@mantine/core";
import { askToRescan, useAddResolvedFiles, useConnection, useResolution, useRoots, type Found, type NewDownload, type Resolution, type ResolutionResult } from "@xdownloader/data";
import { useLanguage, useText } from "@xdownloader/design/i18n";
import { Dialog, Tag } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useEffect, useMemo, useState, type JSX, type ReactNode } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { Lost } from "./AddOne.tsx";
import { initiallySelected, previewUrl, visibleFiles, type KindFilter } from "./pick-files-model.ts";
import "./PickFiles.css";

const LIST = "/downloads";
const RESCAN_EVENT = "xdownloader:resolution-rescan";
// The extension (web/extension/capture/relay.ts STOPPED_QUERY) adds this to the address when the scroll stopped at its limit.
const STOPPED_QUERY = "stopped";

const TEXT = {
  vi: {
    title: "Chọn file cần tải",
    found: "Tìm thấy",
    files: "file",
    on: "trên",
    name: "Lọc theo tên",
    nameHint: "Nhận cả biểu thức như *.zip",
    kind: "Loại",
    kindHint: "Chỉ hiện loại này",
    all: "Tất cả",
    file: "Phần mềm",
    image: "Ảnh",
    media: "Video",
    page: "Trang web",
    list: "File tìm được",
    fits: "Hợp máy này",
    unknownSize: "Chưa rõ dung lượng",
    loading: "Đang tải danh sách file…",
    scanning: "Đang quét trang…",
    failed: "Không tải được danh sách file",
    empty: "Không tìm thấy file nào",
    rescan: "Quét lại, cuộn hết trang",
    limited: "Đã dừng ở giới hạn",
    limitedWhy: "Trang còn dài hơn giới hạn (50 bước hoặc 60 giây), nên chỉ các file tìm được đến đó được liệt kê.",
    download: "Tải file đã chọn",
    addFailed: "Không thêm được file. Mã lỗi: {code}",
  },
  en: {
    title: "Choose files to download",
    found: "Found",
    files: "files",
    on: "on",
    name: "Filter by name",
    nameHint: "Accepts patterns such as *.zip",
    kind: "Type",
    kindHint: "Show only this type",
    all: "All",
    file: "Programs",
    image: "Images",
    media: "Video",
    page: "Web pages",
    list: "Files found",
    fits: "Fits this device",
    unknownSize: "Size unknown",
    loading: "Loading the file list…",
    scanning: "Scanning the page…",
    failed: "Could not load the file list",
    empty: "No files found",
    rescan: "Scan again, scroll the whole page",
    limited: "Stopped at the limit",
    limitedWhy: "The page is longer than the limit (50 steps or 60 seconds), so only the files found up to there are listed.",
    download: "Download chosen files",
    addFailed: "Could not add files. Error code: {code}",
  },
} as const;

type Language = "vi" | "en";
type Unit = { scale: number; name: string };

function unitFor(size: number): Unit {
  if (size >= 1_000_000_000) return { scale: 1_000_000_000, name: "GB" };
  if (size >= 1_000_000) return { scale: 1_000_000, name: "MB" };
  if (size >= 1_000) return { scale: 1_000, name: "KB" };
  return { scale: 1, name: "B" };
}

function sizeText(size: number | null, language: Language): string {
  if (size === null) return TEXT[language].unknownSize;
  const unit = unitFor(size);
  const amount = size / unit.scale;
  const digits = amount < 10 && unit.scale !== 1 && !Number.isInteger(amount) ? 1 : 0;
  const locale = language === "vi" ? "vi-VN" : "en-US";
  const formatted = new Intl.NumberFormat(locale, { maximumFractionDigits: digits, minimumFractionDigits: digits }).format(amount);
  return `${formatted} ${unit.name}`;
}

function sourceText(resolution: Resolution, language: Language): string {
  const words = TEXT[language];
  const locale = language === "vi" ? "vi-VN" : "en-US";
  const count = new Intl.NumberFormat(locale).format(resolution.items.length);
  const source = resolution.title === null ? "" : ` ${words.on} ${resolution.title}`;
  return `${words.found} ${count} ${words.files}${source}`;
}

function typeOptions(language: Language): { value: KindFilter; label: string }[] {
  const words = TEXT[language];
  return [
    { value: "all", label: words.all },
    { value: "file", label: words.file },
    { value: "image", label: words.image },
    { value: "media", label: words.media },
    { value: "page", label: words.page },
  ];
}

function targetFor(name: string, root: string | undefined): NewDownload["target"] {
  return root === undefined ? undefined : { root, folder: "", name };
}

function linksFor(resolution: Resolution, indexes: ReadonlySet<number>, root: string | undefined): NewDownload[] {
  return resolution.items.flatMap((item, index) => {
    if (!indexes.has(index)) return [];
    const target = targetFor(item.name, root);
    const page = resolution.page_url === null ? {} : { page_url: resolution.page_url };
    return [{ url: item.link, resolution: resolution.id, ...page, ...(target === undefined ? {} : { target }) }];
  });
}

function ImageFallback() {
  return (
    <span className="pick-file-fallback" aria-hidden="true" data-preview-fallback="true">
      <svg
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="var(--ink-2)"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <rect x="3" y="4" width="18" height="16" rx="2" />
        <circle cx="9" cy="10" r="1.5" />
        <path d="M21 16l-5-5-4 4-2-2-7 7" />
      </svg>
    </span>
  );
}

function ImagePreview(p: { src: string }) {
  const [failed, setFailed] = useState(false);
  if (failed) return <ImageFallback />;
  return (
    <img
      className="pick-file-thumb"
      src={p.src}
      alt=""
      width={36}
      height={36}
      loading="lazy"
      decoding="async"
      referrerPolicy="no-referrer"
      onError={() => setFailed(true)}
    />
  );
}

function FileRow(p: {
  item: Found;
  preview?: string;
  checked: boolean;
  note?: string;
  info: string;
  onToggle(): void;
}) {
  const label = p.preview === undefined ? p.item.name : (
    <span className="pick-file-label">
      <ImagePreview key={p.preview} src={p.preview} />
      <span className="pick-file-name">{p.item.name}</span>
    </span>
  );
  return (
    <div className="pick">
      <Checkbox checked={p.checked} onChange={p.onToggle} label={label} />
      {p.note !== undefined && <Tag>{p.note}</Tag>}
      <span className="num pick-info">{p.info}</span>
    </div>
  );
}

function toggleIndex(indexes: number[], selected: ReadonlySet<number>, index: number): number[] {
  const next = new Set(indexes.filter((candidate) => selected.has(candidate)));
  if (next.has(index)) next.delete(index);
  else next.add(index);
  return [...next].sort((a, b) => a - b);
}

function PickerList(p: {
  resolutionId: string;
  items: Found[];
  indexes: number[];
  selected: ReadonlySet<number>;
  label: string;
  language: Language;
  disabled: boolean;
  onChange(indexes: number[]): void;
}) {
  const t = useText();
  const words = TEXT[p.language];
  if (p.indexes.length === 0) return <p className="quiet" role="status">{words.empty}</p>;
  const chosenCount = p.indexes.filter((index) => p.selected.has(index)).length;
  const allChosen = chosenCount === p.indexes.length;
  return (
    <fieldset className="pick-files-disabled" disabled={p.disabled}>
      <div className="picker" role="group" aria-label={p.label}>
        <div className="pick pick-all">
          <Checkbox
            label={t("design.select_all")}
            checked={allChosen}
            indeterminate={chosenCount > 0 && !allChosen}
            onChange={() => p.onChange(allChosen ? [] : [...p.indexes])}
          />
          <span className="num">{chosenCount} / {p.indexes.length}</span>
        </div>
        <div className="picks" tabIndex={0} role="region" aria-label={p.label}>
          {p.indexes.map((index) => {
            const item = p.items[index]!;
            const preview = item.kind === "image" ? previewUrl(p.resolutionId, index) : undefined;
            return (
              <FileRow
                key={index}
                item={item}
                {...(preview === undefined ? {} : { preview })}
                checked={p.selected.has(index)}
                {...(item.fits ? { note: words.fits } : {})}
                info={sizeText(item.size, p.language)}
                onToggle={() => p.onChange(toggleIndex(p.indexes, p.selected, index))}
              />
            );
          })}
        </div>
      </div>
    </fieldset>
  );
}

function FileDialog(p: { language: Language; onClose(): void; footer: ReactNode; children: ReactNode }) {
  return <Dialog size={700} title={TEXT[p.language].title} onClose={p.onClose} footer={p.footer}>{p.children}</Dialog>;
}

function PendingDialog(p: {
  result: Exclude<ResolutionResult, { state: "ready" }>;
  language: Language;
  offline: boolean;
  onClose(): void;
}) {
  const words = TEXT[p.language];
  const message = p.result.state === "loading"
    ? <p role="status" className="quiet">{words.loading}</p>
    : <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={words.failed}>{p.result.code}</Message>;
  return (
    <FileDialog language={p.language} onClose={p.onClose} footer={<Button disabled>{words.download}</Button>}>
      {p.offline && <Lost />}
      {message}
    </FileDialog>
  );
}

function usePickerState(id: string, items: Found[]) {
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<KindFilter>("all");
  const [selected, setSelected] = useState<ReadonlySet<number> | null>(null);
  const visible = useMemo(() => visibleFiles(items, query, kind), [items, kind, query]);
  const chosen = selected ?? new Set(initiallySelected(items));

  useEffect(() => {
    setQuery("");
    setKind("all");
    setSelected(null);
  }, [id]);

  function filterByName(value: string) {
    setQuery(value);
    setSelected(new Set(visibleFiles(items, value, kind)));
  }

  function filterByKind(value: string) {
    const next = value as KindFilter;
    setKind(next);
    setSelected(new Set(visibleFiles(items, query, next)));
  }

  return { query, kind, visible, chosen, filterByName, filterByKind, select: setSelected };
}

function rootFor(roots: ReturnType<typeof useRoots>): string | undefined {
  return roots.find((root) => root.default)?.id ?? roots[0]?.id;
}

function useResolvedActions(p: { id: string; resolution: Resolution; chosen: ReadonlySet<number>; root: string | undefined; offline: boolean }) {
  const navigate = useNavigate();
  const add = useAddResolvedFiles();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string>();
  const canAdd = p.resolution.state === "done" && p.chosen.size > 0 && !p.offline && !busy;

  async function addChosen() {
    setBusy(true);
    setFailure(undefined);
    const answer = await add(linksFor(p.resolution, p.chosen, p.root));
    if (answer.state === "accepted") {
      void navigate(LIST);
      return;
    }
    setBusy(false);
    setFailure(answer.code);
  }

  function rescan() {
    const pageUrl = p.resolution.page_url ?? null;
    globalThis.dispatchEvent(new CustomEvent(RESCAN_EVENT, { detail: { resolutionId: p.id, pageUrl } }));
    if (pageUrl !== null) askToRescan(pageUrl);
  }

  return { busy, failure, canAdd, addChosen, rescan };
}

function ResolutionContent(p: {
  resolution: Resolution;
  state: ReturnType<typeof usePickerState>;
  language: Language;
  offline: boolean;
  busy: boolean;
  id: string;
  rescan(): void;
}) {
  if (p.resolution.state === "running") return <p role="status" className="quiet">{TEXT[p.language].scanning}</p>;
  if (p.resolution.state === "failed") {
    return <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={TEXT[p.language].failed}>{p.resolution.failure?.code ?? "resolution.failed"}</Message>;
  }
  const words = TEXT[p.language];
  return (
    <>
      <p className="quiet">{sourceText(p.resolution, p.language)}</p>
      <div className="pick-files-fields">
        <TextInput label={words.name} description={words.nameHint} value={p.state.query} disabled={p.offline || p.busy} onChange={(event) => p.state.filterByName(event.currentTarget.value)} />
        <Select label={words.kind} description={words.kindHint} data={typeOptions(p.language)} value={p.state.kind} disabled={p.offline || p.busy} allowDeselect={false} onChange={(value) => p.state.filterByKind(value as string)} />
      </div>
      <PickerList
        resolutionId={p.id}
        items={p.resolution.items}
        indexes={p.state.visible}
        selected={p.state.chosen}
        label={words.list}
        language={p.language}
        disabled={p.offline || p.busy}
        onChange={(indexes) => p.state.select(new Set(indexes))}
      />
      <Button className="pick-files-rescan" variant="subtle" disabled={p.offline || p.busy} onClick={p.rescan}>
        {words.rescan}
      </Button>
    </>
  );
}

function ResolvedDialog(p: { id: string; resolution: Resolution; language: Language; offline: boolean; limited: boolean; onClose(): void }) {
  const picker = usePickerState(p.id, p.resolution.items);
  const root = rootFor(useRoots().filter((candidate) => candidate.writable));
  const actions = useResolvedActions({ id: p.id, resolution: p.resolution, chosen: picker.chosen, root, offline: p.offline });
  const words = TEXT[p.language];
  const footer = <Button disabled={!actions.canAdd} onClick={() => void actions.addChosen()}>{words.download}</Button>;
  return (
    <FileDialog language={p.language} onClose={p.onClose} footer={footer}>
      {p.offline && <Lost />}
      {p.limited && <Message icon={<span aria-hidden="true">!</span>} title={words.limited}>{words.limitedWhy}</Message>}
      {actions.failure !== undefined && (
        <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={words.failed}>
          {words.addFailed.replace("{code}", actions.failure)}
        </Message>
      )}
      <ResolutionContent resolution={p.resolution} state={picker} language={p.language} offline={p.offline} busy={actions.busy} id={p.id} rescan={actions.rescan} />
    </FileDialog>
  );
}

/** True when the scan stopped at its limit; the mark leaves the address at once, so the notice shows once. */
function useLimitNotice(): boolean {
  const [params, setParams] = useSearchParams();
  const [limited] = useState(() => params.get(STOPPED_QUERY) === "limit");
  useEffect(() => {
    if (!params.has(STOPPED_QUERY)) return;
    const next = new URLSearchParams(params);
    next.delete(STOPPED_QUERY);
    setParams(next, { replace: true });
  }, [params, setParams]);
  return limited;
}

/** V24: choose resolved links, filter them by name and kind, then add the chosen files. */
export function PickFiles(): JSX.Element {
  const language = useLanguage();
  const navigate = useNavigate();
  const id = useSearchParams()[0].get("id") ?? "";
  const limited = useLimitNotice();
  const result = useResolution(id);
  const offline = useConnection().state !== "open";
  const onClose = () => void navigate(LIST);
  if (result.state === "ready") return <ResolvedDialog key={id} id={id} resolution={result.resolution} language={language} offline={offline} limited={limited} onClose={onClose} />;
  return <PendingDialog result={result} language={language} offline={offline} onClose={onClose} />;
}

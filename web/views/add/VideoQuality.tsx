import { Accordion, Button, Checkbox, Select, TextInput } from "@mantine/core";
import { moduleTarget, useAdd, useConnection, useResolution, useSetting, type ResolutionResult } from "@xdownloader/data";
import { KindIcon } from "@xdownloader/blocks/KindIcon.tsx";
import { useLanguage } from "@xdownloader/design/i18n";
import { Choice, Dialog } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useEffect, useMemo, useRef, useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import {
  audioEstimate,
  canDownload,
  clock,
  defaultWant,
  durationText,
  mediaItems,
  mediaWant,
  qualityText,
  readSegment,
  savedWant,
  segmentValue,
  selectedItem,
  titleOf,
  visualFailure,
  type Language,
  type MediaItem,
  type Want,
} from "./video-quality-model.ts";
import "./VideoQuality.css";

const TEXT = {
  vi: {
    title: "Chọn chất lượng video",
    video: "Video",
    quality: "Chất lượng",
    unknownSize: "Chưa rõ dung lượng",
    audioOnly: "Chỉ lấy âm thanh",
    about: "khoảng",
    audio: "Tiếng",
    subtitles: "Phụ đề",
    noSubtitles: "Không",
    automatic: "Tự chọn",
    more: "Tùy chọn khác",
    format: "Định dạng",
    segment: "Chỉ lấy đoạn",
    segmentHint: "Nhập theo dạng 00:10 - 01:20",
    segmentBad: "Nhập thời gian bắt đầu và kết thúc theo dạng phút:giây",
    cover: "Gắn ảnh bìa và chương",
    sponsors: "Bỏ đoạn quảng cáo",
    playlist: "Tải cả danh sách phát",
    loading: "Đang tải thông tin video…",
    failed: "Không tải được thông tin video",
    empty: "Không tìm thấy chất lượng video nào",
    download: "Tải video",
    downloadAudio: "Tải nhạc",
    connectionLost: "Mất kết nối",
    connectionLostText: "Không thể liên hệ với máy đang tải. Kết nối lại để tiếp tục.",
  },
  en: {
    title: "Choose video quality",
    video: "Video",
    quality: "Quality",
    unknownSize: "Size unknown",
    audioOnly: "Audio only",
    about: "about",
    audio: "Audio",
    subtitles: "Subtitles",
    noSubtitles: "None",
    automatic: "Automatic",
    more: "More options",
    format: "Format",
    segment: "Only this part",
    segmentHint: "Enter as 00:10 - 01:20",
    segmentBad: "Enter a start and end time as minutes:seconds",
    cover: "Embed cover and chapters",
    sponsors: "Skip sponsor segments",
    playlist: "Download the whole playlist",
    loading: "Loading video details…",
    failed: "Could not load video details",
    empty: "No video quality was found",
    download: "Download video",
    downloadAudio: "Download audio",
    connectionLost: "Connection lost",
    connectionLostText: "The download engine cannot be reached. Reconnect to continue.",
  },
} as const;

const LIST = "/downloads";
const NONE = "__none";

function languageOptions(values: string[]): { value: string; label: string }[] {
  return values.map((value) => ({ value, label: value === "vi" ? "Tiếng Việt" : value === "en" ? "English" : value }));
}

function languageValue(value: string | null): string {
  return value ?? NONE;
}

function languageChange(value: string | null): string | null {
  return value === NONE ? null : value;
}

function containerValue(value: string | null): Want["container"] {
  return value === "mkv" ? "mkv" : "mp4";
}

function OfflineMessage(p: { language: Language }) {
  const words = TEXT[p.language];
  return <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={words.connectionLost}>{words.connectionLostText}</Message>;
}

function SourceSummary(p: { title: string; seconds: number | null; author: string | null }) {
  const info = [durationText(p.seconds), p.author ?? ""].filter(Boolean).join(" · ");
  return <div className="video-quality-source"><KindIcon kind="video" /><div><span className="strong">{p.title}</span>{info !== "" && <span className="sub num">{info}</span>}</div></div>;
}

function SubmissionFailure(p: { failure: string | undefined; language: Language }) {
  if (p.failure === undefined) return null;
  return <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={TEXT[p.language].failed}>{p.failure}</Message>;
}

function QualityChoices(p: { items: MediaItem[]; want: Want; language: Language; update(next: (current: Want) => Want): void }) {
  const words = TEXT[p.language];
  if (p.want.audio_only) return null;
  return (
    <div className="video-quality-choices" role="radiogroup" aria-label={words.quality}>
      {p.items.map((item, index) => {
        const shown = qualityText(item, p.language, words);
        const chosen = item.height === p.want.height && item.codec === p.want.codec;
        return <Choice key={`${item.height ?? "auto"}-${item.codec ?? ""}-${index}`} on={chosen} onPick={() => p.update((current) => ({ ...current, height: item.height, codec: item.codec, audio_only: false }))} title={shown.title} text={shown.details} />;
      })}
    </div>
  );
}

function LanguageSelect(p: {
  label: string;
  none: string;
  values: string[];
  value: string | null;
  disabled: boolean;
  change(value: string | null): void;
}) {
  return <Select label={p.label} data={[{ value: NONE, label: p.none }, ...languageOptions(p.values)]} value={languageValue(p.value)} allowDeselect={false} disabled={p.disabled} onChange={(value) => p.change(languageChange(value))} />;
}

function LanguageSelects(p: { want: Want; items: MediaItem[]; language: Language; disabled: boolean; update(next: (current: Want) => Want): void }) {
  const words = TEXT[p.language];
  const selected = selectedItem(p.items, p.want)!;
  return (
    <div className="video-quality-languages">
      <LanguageSelect label={words.audio} none={words.automatic} values={selected.audio} value={p.want.audio_language} disabled={p.disabled} change={(value) => p.update((current) => ({ ...current, audio_language: value }))} />
      <LanguageSelect label={words.subtitles} none={words.noSubtitles} values={selected.subtitles} value={p.want.subtitle_language} disabled={p.disabled} change={(value) => p.update((current) => ({ ...current, subtitle_language: value }))} />
    </div>
  );
}

function BooleanOption(p: { label: string; checked: boolean; disabled: boolean; change(value: boolean): void }) {
  return <Checkbox checked={p.checked} label={p.label} disabled={p.disabled} onChange={(event) => p.change(event.currentTarget.checked)} />;
}

function ExtraOptions(p: {
  want: Want;
  segment: string;
  disabled: boolean;
  language: Language;
  update(next: (current: Want) => Want): void;
  updateSegment(value: string): void;
}) {
  const words = TEXT[p.language];
  const parsed = readSegment(p.segment);
  return (
    <Accordion variant="contained">
      <Accordion.Item value="options">
        <Accordion.Control>{words.more}</Accordion.Control>
        <Accordion.Panel>
          <div className="video-quality-options">
            <Select label={words.format} data={[{ value: "mp4", label: "MP4" }, { value: "mkv", label: "MKV" }]} value={p.want.container} allowDeselect={false} disabled={p.disabled} onChange={(value) => p.update((current) => ({ ...current, container: containerValue(value) }))} />
            <TextInput label={words.segment} description={words.segmentHint} error={p.segment !== "" && parsed === undefined ? words.segmentBad : undefined} value={p.segment} disabled={p.disabled} onChange={(event) => p.updateSegment(event.currentTarget.value)} />
            <BooleanOption label={words.cover} checked={p.want.cover} disabled={p.disabled} change={(cover) => p.update((current) => ({ ...current, cover }))} />
            <BooleanOption label={words.sponsors} checked={p.want.skip_sponsors} disabled={p.disabled} change={(skip_sponsors) => p.update((current) => ({ ...current, skip_sponsors }))} />
            <BooleanOption label={words.playlist} checked={p.want.whole_playlist} disabled={p.disabled} change={(whole_playlist) => p.update((current) => ({ ...current, whole_playlist }))} />
          </div>
        </Accordion.Panel>
      </Accordion.Item>
    </Accordion>
  );
}

function ReadyContent(p: {
  result: Extract<ResolutionResult, { state: "ready" }>;
  items: MediaItem[];
  language: Language;
  offline: boolean;
  busy: boolean;
  want: Want;
  update(next: (current: Want) => Want): void;
  segment: string;
  updateSegment(value: string): void;
  failure: string | undefined;
}) {
  const words = TEXT[p.language];
  const selected = selectedItem(p.items, p.want);
  const disabled = p.offline || p.busy;
  const title = titleOf(p.result.resolution, selected, words.video);
  if (p.items.length === 0) {
    return <><SourceSummary title={title} seconds={null} author={null} /><p role="status" className="quiet">{words.empty}</p></>;
  }
  return (
    <>
      {p.offline && <OfflineMessage language={p.language} />}
      <SubmissionFailure failure={p.failure} language={p.language} />
      <SourceSummary title={title} seconds={selected!.seconds} author={selected!.author} />
      <fieldset className="video-quality-controls" disabled={disabled}>
        <QualityChoices items={p.items} want={p.want} language={p.language} update={p.update} />
        <Checkbox
          checked={p.want.audio_only}
          label={`${words.audioOnly} (${audioEstimate(selected!.seconds, p.language, words.about, words.unknownSize)})`}
          onChange={(event) => {
            const checked = event.currentTarget.checked;
            p.update((current) => ({ ...current, audio_only: checked }));
          }}
        />
        <LanguageSelects want={p.want} items={p.items} language={p.language} disabled={disabled} update={p.update} />
        <ExtraOptions want={p.want} segment={p.segment} disabled={disabled} language={p.language} update={p.update} updateSegment={p.updateSegment} />
      </fieldset>
    </>
  );
}

function ResolutionContent(p: {
  result: ResolutionResult;
  items: MediaItem[];
  language: Language;
  offline: boolean;
  busy: boolean;
  want: Want;
  update(next: (current: Want) => Want): void;
  segment: string;
  updateSegment(value: string): void;
  failure: string | undefined;
}) {
  const words = TEXT[p.language];
  if (p.result.state === "loading") return <p role="status" className="quiet">{words.loading}</p>;
  if (p.result.state === "failed") return <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={words.failed}>{p.result.code}</Message>;
  if (p.result.resolution.state === "running") return <p role="status" className="quiet">{words.loading}</p>;
  if (p.result.resolution.state === "failed") return <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={words.failed}>{p.result.resolution.failure?.code ?? "resolution.failed"}</Message>;
  return <ReadyContent {...p} result={p.result} />;
}

export function VideoQuality(): JSX.Element {
  const navigate = useNavigate();
  const [search] = useSearchParams();
  const id = search.get("id") ?? "";
  const language = useLanguage();
  const words = TEXT[language];
  const result = useResolution(id);
  const offline = useConnection().state !== "open";
  const add = useAdd();
  const setting = useSetting<Want | null>(moduleTarget("media"), "last");
  const [want, setWant] = useState<Want>(() => defaultWant([]));
  const [segment, setSegment] = useState("");
  const [failure, setFailure] = useState<string>();
  const [busy, setBusy] = useState(false);
  const touched = useRef(false);
  const hydratedId = useRef("");
  const items = useMemo(() => mediaItems(result.state === "ready" ? result.resolution.items : []), [result]);
  const selected = selectedItem(items, want);
  const parsedSegment = readSegment(segment);
  const active = canDownload(result, selected, offline, busy, parsedSegment);

  useEffect(() => {
    if (result.state !== "ready") return;
    if (hydratedId.current !== id) {
      hydratedId.current = id;
      touched.current = false;
    }
    if (touched.current) return;
    const next = savedWant(setting.ready ? setting.value : undefined, items);
    setWant(next);
    setSegment(segmentValue(next));
  }, [id, result, setting.ready, setting.value, items]);

  function update(next: (current: Want) => Want): void {
    touched.current = true;
    setFailure(undefined);
    setWant(next);
  }

  function updateSegment(value: string): void {
    touched.current = true;
    setFailure(undefined);
    setSegment(value);
  }

  async function download(item: MediaItem, segmentRange: Exclude<typeof parsedSegment, undefined>): Promise<void> {
    const media = mediaWant(want, item, segmentRange);
    setBusy(true);
    setFailure(undefined);
    if (setting.ready) await setting.save(media);
    const answer = await add({ url: item.link, media }, crypto.randomUUID());
    setBusy(false);
    if (answer.kind === "added") {
      void navigate(LIST);
    } else {
      setFailure(visualFailure(answer.code, language, media.audio_only));
    }
  }

  const submit = active ? () => void download(selected!, parsedSegment!) : undefined;
  const footer = <Button disabled={!active} onClick={submit}>{want.audio_only ? words.downloadAudio : words.download}</Button>;
  return (
    <Dialog title={words.title} size={640} onClose={() => void navigate(LIST)} footer={footer}>
      <ResolutionContent result={result} items={items} language={language} offline={offline} busy={busy} want={want} update={update} segment={segment} updateSegment={updateSegment} failure={failure} />
    </Dialog>
  );
}

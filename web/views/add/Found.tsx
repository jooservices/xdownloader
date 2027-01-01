import { Button } from "@mantine/core";
import type { Probe, Probing } from "@xdownloader/data";
import { KindIcon } from "@xdownloader/blocks/KindIcon.tsx";
import { useLanguage, useText, type Key } from "@xdownloader/design/i18n";
import { Tag } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { kindOf, sizeText, stepOf, type Step } from "./add-model.ts";

const STEP_BUTTON: Record<Exclude<Step, "none">, Key> = {
  pick: "add.pick",
  quality: "add.quality",
  torrent: "add.torrent_look",
  duplicate: "add.duplicate_do",
};

const SUB: Record<Probe["kind"], Key | undefined> = {
  file: undefined,
  page: "add.page",
  media: "add.media",
  torrent: "add.torrent",
};

function Line(p: { probe: Probe; busy: boolean; go(step: Exclude<Step, "none">): void }) {
  const t = useText();
  const language = useLanguage();
  const step = stepOf(p.probe);
  const { probe } = p;
  const kind = SUB[probe.kind];
  const size = probe.size === null ? t("add.size_unknown") : sizeText(probe.size, language);
  const facts = [size, t(probe.resumable ? "add.resumable" : "add.not_resumable"), t("add.free", { size: sizeText(probe.free_bytes, language) })];
  return (
    <div className="add-found">
      <KindIcon kind={kindOf(probe)} />
      <div>
        <span className="strong">{probe.name}</span>
        <span className="sub num">{(kind === undefined ? facts : [t(kind), ...facts]).join(" · ")}</span>
      </div>
      {step === "duplicate" && <Tag tone="warn">{t("add.duplicate_tag")}</Tag>}
      {step !== "none" && (
        <Button variant={step === "duplicate" ? "default" : "filled"} size="compact-sm" loading={p.busy} onClick={() => p.go(step)}>
          {t(STEP_BUTTON[step])}
        </Button>
      )}
    </div>
  );
}

/** What the engine says about the link: a line for the file, or the next step that its kind needs. */
export function Found(p: { probing: Probing; busy: boolean; go(step: Exclude<Step, "none">): void }) {
  const t = useText();
  const { probing } = p;
  if (probing.state === "idle") {
    return null;
  }
  if (probing.state === "loading") {
    return (
      <p role="status" className="quiet">
        {t("add.checking")}
      </p>
    );
  }
  if (probing.state === "failed") {
    return (
      <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("add.failed_title")}>
        {t("add.probe_failed", { code: probing.code })}
      </Message>
    );
  }
  return <Line probe={probing.probe} busy={p.busy} go={p.go} />;
}

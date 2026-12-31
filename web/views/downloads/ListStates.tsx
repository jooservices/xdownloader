import { Button } from "@mantine/core";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import { useText } from "@xdownloader/design/i18n";
import { Message } from "@xdownloader/design/Message";

const GHOSTS = 9;

/** The list is being read: grey bars where the rows will be. */
export function Ghosts() {
  const t = useText();
  return (
    <div role="status" aria-label={t("list.loading")} className="ghosts">
      {Array.from({ length: GHOSTS }, (_, at) => (
        <div key={at} className="ghost">
          <span className="ghost-box" />
          <span className="ghost-name" style={{ width: `${40 - (at % 4) * 5}%` }} />
          <span className="ghost-bar" />
        </div>
      ))}
    </div>
  );
}

export function Offline(p: { retry(): void }) {
  const t = useText();
  return (
    <Message
      tone="bad"
      icon={<Glyph name="cloud_off" size={44} />}
      title={t("list.offline_title")}
      actions={<Button onClick={p.retry}>{t("list.reconnect")}</Button>}
    >
      {t("list.offline_text")}
    </Message>
  );
}

export function Empty(p: { add(): void }) {
  const t = useText();
  return (
    <Message
      icon={<Glyph name="inbox" size={44} />}
      title={t("list.empty_title")}
      actions={
        <Button leftSection={<Glyph name="plus" size={18} />} onClick={p.add}>
          {t("list.add")}
        </Button>
      }
    >
      {t("list.empty_text")}
    </Message>
  );
}

export function NoMatch(p: { clear(): void }) {
  const t = useText();
  return (
    <Message
      icon={<Glyph name="inbox" size={44} />}
      title={t("list.none_title")}
      actions={
        <Button variant="default" onClick={p.clear}>
          {t("filter.clear")}
        </Button>
      }
    >
      {t("list.none_text")}
    </Message>
  );
}

export function Unreadable(p: { code: string; retry(): void }) {
  const t = useText();
  return (
    <Message
      tone="bad"
      icon={<Glyph name="warn" size={44} />}
      title={t("list.failed_title")}
      actions={<Button onClick={p.retry}>{t("list.retry")}</Button>}
    >
      {t("list.failed_text", { code: p.code })}
    </Message>
  );
}

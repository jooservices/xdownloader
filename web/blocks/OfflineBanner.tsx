import { useText, type Key } from "@xdownloader/design/i18n";
import type { JSX } from "react";
import { Icon } from "./Icon.tsx";
import "./blocks.css";

export type Lost = "offline" | "engine_stopped" | "signed_out" | "other_version";

const WORDS: Record<Lost, { title: Key; text: Key }> = {
  offline: { title: "frame.offline_title", text: "frame.offline_text" },
  engine_stopped: { title: "connection.lost", text: "connection.lost_text" },
  signed_out: { title: "frame.signed_out_title", text: "frame.signed_out_text" },
  other_version: { title: "frame.other_version_title", text: "frame.other_version_text" },
};

/** Above the content of every view while the connection is not open. What the user typed stays where it is. */
export function OfflineBanner(p: { state: Lost; onRetry(): void }): JSX.Element {
  const t = useText();
  const words = WORDS[p.state];
  return (
    <div className="offline-banner" role="alert">
      <Icon name="alert" size={22} />
      <div className="offline-words">
        <strong>{t(words.title)}</strong>
        <span>{t(words.text)}</span>
      </div>
      <button type="button" className="offline-retry" onClick={p.onRetry}>
        {t("frame.retry_now")}
      </button>
    </div>
  );
}

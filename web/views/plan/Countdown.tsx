import { Button } from "@mantine/core";
import { useEffect, useState, type JSX } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { moduleTarget, useConnection, useSetting } from "@xdownloader/data";
import { describeError } from "@xdownloader/design/errors";
import { useText, type Key } from "@xdownloader/design/i18n";
import { Dialog } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { Lost } from "../add/AddOne.tsx";
import { COUNT_SECONDS, actionKey, phaseOf, secondsLeft, untilOf, type Phase } from "./countdown-model.ts";
import "./Countdown.css";

const HOME = "/downloads";
const WIDTH = 460;
const TICK_MS = 250;
const NOTHING = "nothing";
const SCHEDULE = moduleTarget("schedule");

/** The time now in ms, read again four times a second so that a slow timer never skips a number. */
function useNow(on: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) {
      return undefined;
    }
    const timer = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(timer);
  }, [on]);
  return now;
}

function Fault(p: { code: string }) {
  const t = useText();
  const found = describeError(p.code);
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t(found.entry.title, found.values)}>
      {t(found.entry.text, found.values)}
    </Message>
  );
}

function Clock(p: { seconds: number }): JSX.Element {
  const t = useText();
  return (
    <div className="count-clock">
      <p className="count-number" role="timer" aria-label={t("countdown.seconds", { count: p.seconds })}>
        <strong>{p.seconds}</strong>
        <span>{t("countdown.unit", { count: p.seconds })}</span>
      </p>
      <div className="bar-track" role="progressbar" aria-label={t("countdown.bar")} aria-valuemin={0} aria-valuemax={COUNT_SECONDS} aria-valuenow={p.seconds}>
        <i style={{ width: `${(p.seconds / COUNT_SECONDS) * 100}%`, background: "var(--accent)" }} />
      </div>
      <p className="count-text">{t("countdown.text")}</p>
    </div>
  );
}

function Body(p: { phase: Phase; seconds: number; action: Key | undefined }): JSX.Element {
  const t = useText();
  if (p.phase === "waiting") {
    return <div role="status" aria-label={t("countdown.loading")} className="count-ghost"><span /><span /></div>;
  }
  if (p.phase === "cancelled") {
    return <Message icon={<span aria-hidden="true">✓</span>} title={t("countdown.cancelled_title")}>{t("countdown.cancelled_text")}</Message>;
  }
  if (p.phase === "now" && p.action !== undefined) {
    return <Message icon={<span aria-hidden="true">…</span>} title={t("countdown.now_title")}>{t("countdown.now_text", { action: t(p.action) })}</Message>;
  }
  return <Clock seconds={p.seconds} />;
}

/** V29: the sixty seconds before the computer shuts down, sleeps or quits. /schedule/countdown?until=<ms> */
export function Countdown(): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const off = useConnection().state !== "open";
  const when = useSetting<string>(SCHEDULE, "when_done");
  const asked = useSearchParams()[0].get("until");
  const [until] = useState(() => untilOf(asked, Date.now()));
  const [pressed, setPressed] = useState(false);
  const [fault, setFault] = useState<string>();
  const [busy, setBusy] = useState(false);
  const now = useNow(!pressed);
  const seconds = secondsLeft(until, now);
  const phase = phaseOf({ ready: when.value !== undefined, when: when.value, seconds, pressed });
  const action = actionKey(when.value);
  const close = () => void navigate(HOME);

  async function cancel() {
    setBusy(true);
    const saved = await when.save(NOTHING);
    setBusy(false);
    setFault(saved.kind === "saved" ? undefined : saved.kind === "failed" ? saved.code : "revision.old");
  }

  return (
    <Dialog
      title={action === undefined ? t("countdown.cancelled_title") : t("countdown.title", { action: t(action) })}
      size={WIDTH}
      onClose={close}
      footer={phase === "counting" ? (
        <>
          <Button variant="default" disabled={off || busy} onClick={() => setPressed(true)}>{t("countdown.do_now")}</Button>
          <Button disabled={off || busy} onClick={() => void cancel()}>{t("countdown.cancel")}</Button>
        </>
      ) : (
        <Button variant="default" onClick={close}>{t("design.close")}</Button>
      )}
    >
      {off && <Lost />}
      {fault !== undefined && <Fault code={fault} />}
      <Body phase={phase} seconds={seconds} action={action} />
    </Dialog>
  );
}

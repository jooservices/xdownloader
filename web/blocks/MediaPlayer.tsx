import { useCallback, useEffect, useRef, useState } from "react";

export type Span = [number, number];

const MARGIN = 0.25;
const RETRY_MS = 1000;
const NETWORK_ERROR = 2;

type Props = {
  src: string;
  /** Seconds that exist on disk, estimated from bytes: seconds = bytes / size x length. */
  ready: Span[];
  kind: "video" | "audio";
  /** The download is still running; only then the player asks again. */
  running?: boolean;
  /** Opens the file in another app (or saves it on this machine). */
  onOpen?: () => void;
  openLabel?: string;
  waitingText?: string;
  unsupportedText?: string;
};

/** Seconds left in the ready part that holds `at`; 0 when `at` is in no part. */
function room(ready: Span[], at: number): number {
  const part = ready.find(([from, to]) => at >= from && at <= to);
  return part ? part[1] - at : 0;
}

/** True when the playing place is at the end of a part and the file goes on. */
function atEdge(ready: Span[], at: number, length: number): boolean {
  const part = ready.find(([from, to]) => at >= from && at <= to);
  return part !== undefined && part[1] < length && part[1] - at < MARGIN;
}

function Marks(p: { ready: Span[]; length: number }) {
  if (!(p.length > 0) || !Number.isFinite(p.length)) return null;
  return (
    <div className="media-ready" aria-hidden="true">
      {p.ready.map(([from, to]) => (
        <span
          key={`${from}-${to}`}
          style={{
            position: "absolute",
            left: `${(from / p.length) * 100}%`,
            width: `${((to - from) / p.length) * 100}%`,
          }}
        />
      ))}
    </div>
  );
}

export function MediaPlayer(p: Props) {
  const el = useRef<HTMLMediaElement>(null);
  const back = useRef<number | null>(null);
  const [length, setLength] = useState(0);
  const [waiting, setWaiting] = useState(false);
  const [unsupported, setUnsupported] = useState(false);
  const running = p.running ?? true;

  const check = useCallback(() => {
    const media = el.current as HTMLMediaElement;
    if (atEdge(p.ready, media.currentTime, media.duration)) {
      media.pause();
      setWaiting(true);
    }
  }, [p.ready]);

  const tick = useCallback(() => {
    const media = el.current as HTMLMediaElement;
    if (room(p.ready, media.currentTime) > MARGIN) {
      setWaiting(false);
      void media.play();
      return;
    }
    back.current = media.currentTime;
    media.load();
  }, [p.ready]);

  useEffect(() => {
    if (!waiting || !running) return;
    const timer = setInterval(tick, RETRY_MS);
    return () => clearInterval(timer);
  }, [waiting, running, tick]);

  const onMetadata = () => {
    const media = el.current as HTMLMediaElement;
    setLength(media.duration);
    if (back.current !== null) {
      media.currentTime = back.current;
      back.current = null;
    }
  };

  const onError = () => {
    const code = el.current?.error?.code;
    if (code === undefined) return;
    if (code === NETWORK_ERROR) setWaiting(true);
    else setUnsupported(true);
  };

  const Tag = p.kind;
  return (
    <div className="media-player">
      <Tag
        ref={el as never}
        src={p.src}
        controls
        onLoadedMetadata={onMetadata}
        onDurationChange={onMetadata}
        onTimeUpdate={check}
        onWaiting={() => setWaiting(true)}
        onError={onError}
      />
      <Marks ready={p.ready} length={length} />
      {waiting && !unsupported && (
        <p role="status">{p.waitingText ?? "đang chờ dữ liệu"}</p>
      )}
      {unsupported && (
        <div role="alert">
          <p>{p.unsupportedText ?? "Trình duyệt không phát được định dạng này"}</p>
          {p.onOpen && (
            <button type="button" onClick={p.onOpen}>
              {p.openLabel ?? "Mở bằng app khác"}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

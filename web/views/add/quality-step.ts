import { useState } from "react";
import { useNavigate } from "react-router";
import { readResolution, startResolution, useAdd, type Resolution } from "@xdownloader/data";
import { qualityStep } from "./add-model.ts";
import { defaultWant, mediaItems } from "./video-quality-model.ts";

const LIST = "/downloads";
const POLL_MS = 1000;

type Resolved = { state: "done"; resolution: Resolution } | { state: "failed"; code: string };

const pause = () => new Promise<void>((done) => setTimeout(done, POLL_MS));

/** Asks the engine what the link holds and waits until it has finished looking. */
export async function resolveLink(url: string): Promise<Resolved> {
  const started = await startResolution(url);
  if (started.state === "failed") return started;
  for (;;) {
    const read = await readResolution(started.id);
    if (read.state === "failed") return read;
    const { resolution } = read as Extract<typeof read, { state: "ready" }>;
    if (resolution.state === "running") {
      await pause();
    } else {
      return resolution.state === "done" ? { state: "done", resolution } : { state: "failed", code: resolution.failure?.code ?? "resolution.failed" };
    }
  }
}

/** The step after "Choose quality" in V22: one quality is added as it is, more (or none) open V26 for the resolution. */
export function useQualityStep(link: string, key: string) {
  const navigate = useNavigate();
  const add = useAdd();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();

  async function open() {
    setBusy(true);
    setFailed(undefined);
    const resolved = await resolveLink(link.trim());
    if (resolved.state === "failed") return stop(resolved.code);
    const { resolution } = resolved;
    if (qualityStep(resolution) === "ask") {
      void navigate(`${LIST}/add/quality?id=${encodeURIComponent(resolution.id)}`);
      return;
    }
    const items = mediaItems(resolution.items);
    const added = await add({ url: items[0]!.link, media: defaultWant(items) }, key);
    if (added.kind === "added") {
      void navigate(LIST);
      return;
    }
    stop(added.code);
  }

  function stop(code: string) {
    setBusy(false);
    setFailed(code);
  }

  return { busy, failed, open };
}

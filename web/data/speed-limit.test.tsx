import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { forgetSettings, moduleTarget, useSetting } from "./engine-settings.ts";
import { useSpeedLimit } from "./frame.ts";
import { store } from "./store.ts";
import { startEngine } from "./testkit.ts";

vi.mock("./events.ts", () => ({ getClient: () => ({ start: () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));

const FIVE_MB = 5_000_000;
const PRESETS = [1_000_000, 5_000_000, null];

beforeEach(() => {
  forgetSettings();
  store.setConnection("open");
});

afterEach(cleanup);

function mounted() {
  const engine = startEngine();
  engine.setModule("core", { bytes_per_sec: null, speed_presets: PRESETS }, 1);
  const view = renderHook(() => ({ setting: useSetting<number | null>(moduleTarget("core"), "bytes_per_sec"), speed: useSpeedLimit() }));
  return { engine, view };
}

async function saved(view: ReturnType<typeof mounted>["view"]) {
  await waitFor(() => expect(view.result.current.setting.ready && view.result.current.speed.ready).toBe(true));
  let result: unknown;
  await act(async () => void (result = await view.result.current.setting.save(FIVE_MB)));
  return result;
}

test("AC1 given both hooks mounted, when the settings page saves 5 MB/s, then the frame menu shows 5 MB/s", async () => {
  const { view } = mounted();
  const result = await saved(view);
  expect({ result, shown: view.result.current.speed.limit, stored: view.result.current.setting.value }).toEqual({
    result: { kind: "saved" },
    shown: FIVE_MB,
    stored: FIVE_MB,
  });
});

test("AC2 given that save, when a preset is picked, then the request carries the new ETag and is accepted", async () => {
  const { engine, view } = mounted();
  const save = await saved(view);
  let picked: unknown;
  await act(async () => void (picked = await view.result.current.speed.set(1_000_000)));
  expect({
    save,
    picked,
    patches: engine.settingPatches.map((patch) => [patch.body.bytes_per_sec, patch.ifMatch, patch.status]),
  }).toEqual({
    save: { kind: "saved" },
    picked: { kind: "saved" },
    patches: [
      [FIVE_MB, '"1"', 200],
      [1_000_000, '"2"', 200],
    ],
  });
});

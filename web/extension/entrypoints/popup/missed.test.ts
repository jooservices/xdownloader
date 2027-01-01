// @vitest-environment happy-dom
import { describe, expect, it } from "vitest";
import { ENGINE_OFF_STORAGE_KEY, type CaptureMiss } from "../../capture/policy.ts";
import { mergeMissed, showMissed } from "./missed.ts";

const engineOffRow: CaptureMiss = {
  at: "2026-12-31T00:01:00.000Z",
  link: "https://files.test/offline.zip",
  page: "",
  name: "offline.zip",
  site: "files.test",
  reason: "engine_off",
};

const smallRow: CaptureMiss = {
  at: "2026-12-31T00:02:00.000Z",
  link: "https://files.test/tiny.zip",
  page: "",
  name: "tiny.zip",
  site: "files.test",
  reason: "small",
};

describe("popup missed rows", () => {
  it("shows engine_off rows from storage.session first before engine missed rows", async () => {
    expect(mergeMissed([engineOffRow], [smallRow]).map((row) => row.reason)).toEqual(["engine_off", "small"]);

    const list = document.createElement("ul");
    list.hidden = true;
    await showMissed(
      {
        get: async () => ({ [ENGINE_OFF_STORAGE_KEY]: [engineOffRow] }),
      },
      async () => [smallRow],
      list,
    );
    expect(list.hidden).toBe(false);
    const items = [...list.querySelectorAll("li")].map((node) => node.textContent);
    expect(items).toEqual(["offline.zip — engine_off", "tiny.zip — small"]);
  });

  it("hides the list when empty and tolerates missing or failing stores", async () => {
    const list = document.createElement("ul");
    await showMissed(undefined, async () => Promise.reject(new Error("offline")), list);
    expect(list.hidden).toBe(true);
    expect(list.children.length).toBe(0);

    await showMissed(
      {
        get: async () => Promise.reject(new Error("storage unavailable")),
      },
      async () => [{ ...smallRow, name: "" }],
      list,
    );
    expect(list.hidden).toBe(false);
    expect(list.querySelector("li")?.textContent).toBe("https://files.test/tiny.zip — small");
  });
});

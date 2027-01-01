// @vitest-environment happy-dom
import { describe, expect, it } from "vitest";
import { DEFAULT_POLICY, ENGINE_OFF_STORAGE_KEY, type CaptureMiss } from "../../capture/policy.ts";
import { copyForMiss, mergeMissed, showMissed, skipSitesAfterAllowing, skipSitesAfterToggle, typesAfterMiss } from "./missed.ts";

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

  it("maps each missed reason to the ticket sentence, action, and English copy", () => {
    const cases: [CaptureMiss["reason"], string, string | null][] = [
      ["human_check", "Trang đòi xác minh người thật", "verify"],
      ["site", "Trang này trong danh sách bỏ qua", "unskip"],
      ["private", "Cửa sổ ẩn danh", "force"],
      ["inline", "Trình duyệt mở file này", "force"],
      ["once", "Link chỉ dùng một lần", null],
      ["cookie", "Thiếu quyền cookie", "options"],
      ["off", "Đang tắt bắt link", "settings"],
      ["engine_off", "App không chạy", "app"],
    ];
    for (const [reason, copy, action] of cases) {
      const row = { ...smallRow, reason };
      expect(copyForMiss(row, DEFAULT_POLICY, "vi")).toMatchObject({ reason: copy, action });
      expect(copyForMiss(row, DEFAULT_POLICY, "en").reason).not.toBe(copy);
    }
    expect(copyForMiss({ ...smallRow, reason: "type" }, DEFAULT_POLICY, "en")).toMatchObject({
      reason: "This file type is not captured",
      actionLabel: "Always capture this type",
    });
  });

  it("shows the effective site minimum and the configured bypass key in both sizes and names", () => {
    const siteRule = { site: "files.test", types: ["zip"], min_bytes: 1_500_000, take_inline: false };
    expect(copyForMiss(smallRow, null, "vi").reason).toBe("Nhỏ hơn mức 512 KB");
    expect(copyForMiss(smallRow, { ...DEFAULT_POLICY, site_rules: [siteRule] }, "en").reason).toBe("Smaller than 1.5 MB");
    expect(copyForMiss({ ...smallRow, reason: "key" }, { ...DEFAULT_POLICY, bypass_key: "ctrl" }, "vi").reason).toBe("Bạn giữ phím Ctrl khi bấm");
    expect(copyForMiss({ ...smallRow, reason: "key" }, { ...DEFAULT_POLICY, bypass_key: "shift" }, "en").reason).toBe("You held Shift while clicking");
    expect(copyForMiss({ ...smallRow, reason: "key" }, null, "en").reason).toBe("You held Alt while clicking");
    expect(copyForMiss({ ...smallRow, reason: "small" }, DEFAULT_POLICY, "en").reason).toBe("Smaller than 512 KB");
  });

  it("toggles and removes only matching skip rules and learns a missing extension once", () => {
    const blocked = { ...DEFAULT_POLICY, skip_sites: ["bank.test", "files.test"] };
    expect(skipSitesAfterToggle(blocked, "https://bank.test/inbox")).toEqual(["files.test"]);
    expect(skipSitesAfterToggle(blocked, "https://new.test/inbox")).toEqual(["bank.test", "files.test", "new.test"]);
    expect(skipSitesAfterToggle(blocked, "")).toEqual(blocked.skip_sites);
    expect(skipSitesAfterAllowing(blocked, "shop.bank.test")).toEqual(["files.test"]);
    expect(skipSitesAfterAllowing(blocked, "")).toEqual(blocked.skip_sites);
    expect(typesAfterMiss(DEFAULT_POLICY, { link: "https://files.test/new.docx", name: "" })).toContain("docx");
    expect(typesAfterMiss(DEFAULT_POLICY, { link: "https://files.test/notes", name: "notes" })).toBeNull();
    expect(typesAfterMiss({ ...DEFAULT_POLICY, types: ["docx"] }, { link: "https://files.test/new.docx", name: "new.docx" })).toEqual(["docx"]);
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

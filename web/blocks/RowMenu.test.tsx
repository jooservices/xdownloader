import { render, screen } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { describe, expect, it, vi } from "vitest";
import { download } from "./fixtures.ts";
import { RowMenu, actionsFor } from "./RowMenu.tsx";
import type { RowAction, State } from "./types.ts";

const ALWAYS: RowAction[] = ["details", "copy_link", "remove"];
const TABLE: Record<State, RowAction[]> = {
  held: ["urgent", "settings", "move", "queue", "pause"],
  queued: ["urgent", "settings", "move", "queue", "pause"],
  running: ["settings", "queue", "pause"],
  paused: ["urgent", "settings", "move", "queue", "resume"],
  failed: ["settings", "move", "queue", "resume", "again"],
  completed: ["download_here", "move", "again"],
};

const sorted = (list: RowAction[]) => [...list].sort();

describe("actionsFor", () => {
  it.each(Object.keys(TABLE) as State[])("state %s has exactly the actions of the table", (state) => {
    const got = actionsFor({ state, page_url: null }, []);
    expect(sorted(got)).toEqual(sorted([...ALWAYS, ...TABLE[state]]));
  });

  it("a download held for a human check adds verify first, others do not have it", () => {
    const held = actionsFor({ state: "held", page_url: null, hold: { code: "source.human_check", values: {} } }, []);
    expect(held[0]).toBe("verify");
    expect(actionsFor({ state: "held", page_url: null, hold: { code: "assist.needs_consent", values: {} } }, [])).not.toContain("verify");
    expect(actionsFor({ state: "held", page_url: null, hold: null }, [])).not.toContain("verify");
  });

  it("completed with system.open offers open and open_folder, not download_here", () => {
    const got = actionsFor({ state: "completed", page_url: null }, ["system.open"]);
    expect(sorted(got)).toEqual(sorted([...ALWAYS, "open", "open_folder", "move", "again"]));
  });

  it("a page_url adds open_page", () => {
    const got = actionsFor({ state: "running", page_url: "https://example.com/p" }, []);
    expect(got).toContain("open_page");
    expect(actionsFor({ state: "running", page_url: null }, [])).not.toContain("open_page");
  });

  it("send only with fleet.move", () => {
    expect(actionsFor({ state: "running", page_url: null }, ["fleet.move"])).toContain("send");
    expect(actionsFor({ state: "running", page_url: null }, ["system.open"])).not.toContain("send");
  });

  it("has no repeated action and keeps a stable order", () => {
    const got = actionsFor({ state: "failed", page_url: "x" }, ["fleet.move"]);
    expect(new Set(got).size).toBe(got.length);
    expect(got.slice(0, 5)).toEqual(TABLE.failed);
    expect(got.slice(-3)).toEqual(ALWAYS);
  });
});

describe("RowMenu", () => {
  it("lists each action as a menu item and reports the chosen one", async () => {
    const act = vi.fn();
    const item = download({ state: "paused", page_url: "https://example.com/p" });
    render(
      <LanguageProvider language="en">
        <RowMenu item={item} can={[]} act={{ toggle: vi.fn(), select: vi.fn(), menu: vi.fn(), act }} />
      </LanguageProvider>,
    );
    const items = screen.getAllByRole("menuitem");
    expect(items).toHaveLength(actionsFor(item, []).length);
    await userEvent.click(screen.getByRole("menuitem", { name: "Resume" }));
    expect(act).toHaveBeenCalledWith("d1", "resume");
  });
});

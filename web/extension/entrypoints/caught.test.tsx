// @vitest-environment happy-dom
import { act } from "react";
import axe from "axe-core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { sampleFacts, type NoticeFacts } from "../capture/notice.ts";
import { applyHostMessage, shadowCss, startCaught, type NoticeEnv, type PageLink } from "./caught.content.tsx";

const AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

class FakeLink implements PageLink {
  sent: unknown[] = [];
  private readonly messages: Array<(message: unknown) => void> = [];
  private readonly ends: Array<() => void> = [];

  postMessage(message: unknown): void {
    this.sent.push(message);
  }

  onMessage = { addListener: (callback: (message: unknown) => void): void => { this.messages.push(callback); } };

  onDisconnect = { addListener: (callback: () => void): void => { this.ends.push(callback); } };

  say(message: unknown): void {
    for (const callback of this.messages) callback(message);
  }

  disconnect(): void {
    for (const callback of this.ends) callback();
  }
}

function env(now: () => number = () => 0): NoticeEnv {
  return { language: "vi", scheme: "light", href: "https://nodejs.org/download", now };
}

function show(patch: Partial<NoticeFacts> = {}, shownAt = 0): { type: "show"; notice: NoticeFacts } {
  return { type: "show", notice: { ...sampleFacts(), shownAt, ...patch } };
}

async function open(link: FakeLink, noticeEnv: NoticeEnv = env()): Promise<ShadowRoot> {
  let shadow!: ShadowRoot;
  await act(async () => {
    shadow = startCaught(link, noticeEnv, document);
  });
  return shadow;
}

function axeHost(shadow: ShadowRoot, scheme: string): HTMLElement {
  const host = document.createElement("div");
  host.id = "axe-host";
  host.lang = "vi";
  host.setAttribute("data-mantine-color-scheme", scheme);
  const style = document.createElement("style");
  style.textContent = (shadow.querySelector("style")?.textContent ?? "").replaceAll(":host", "#axe-host");
  const notice = shadow.querySelector(".notice");
  host.append(style);
  if (notice !== null) host.append(notice.cloneNode(true));
  document.body.append(host);
  return host;
}

afterEach(() => {
  vi.useRealTimers();
  document.getElementById("xdl-caught")?.remove();
  document.getElementById("axe-host")?.remove();
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("V68 notice", () => {
  it("draws the sample inside a closed shadow at the upper right", async () => {
    const link = new FakeLink();
    let shadow!: ShadowRoot;
    await act(async () => {
      shadow = startCaught(link, env(), document);
      link.say(show());
    });
    await act(async () => {
      link.say(show({ name: "later.msi" }));
    });
    const host = document.getElementById("xdl-caught");
    expect(host?.shadowRoot).toBeNull();
    expect(shadow.textContent).toContain("Đang tải bằng app");
    expect(shadow.textContent).toContain("later.msi · 31 MB");
    expect(shadow.textContent).toContain("Xem");
    expect(shadow.textContent).toContain("Để trình duyệt tải");
    expect(host?.getAttribute("data-mantine-color-scheme")).toBe("light");
    expect(host?.lang).toBe("vi");
    expect(host?.style.top).toBe("12px");
    expect(host?.style.right).toBe("12px");
    expect(host?.style.position).toBe("fixed");
    expect(link.sent[0]).toEqual({ type: "ready", href: "https://nodejs.org/download" });
    const style = shadow.querySelector("style")?.textContent ?? "";
    expect(style).toContain(":host");
    expect(style).not.toContain("@import");
    expect(style).not.toContain(":root");
  });

  it("AC1 uses the English dark copy", async () => {
    const link = new FakeLink();
    const shadow = await open(link, { ...env(), language: "en", scheme: "dark" });
    await act(async () => {
      link.say(show());
    });
    expect(shadow.textContent).toContain("Downloading with the app");
    expect(shadow.textContent).toContain("View");
    expect(shadow.textContent).toContain("Let the browser do it");
    expect(document.getElementById("xdl-caught")?.getAttribute("data-mantine-color-scheme")).toBe("dark");
  });

  it("shows the V69 cookie permission hint", async () => {
    vi.useFakeTimers();
    const link = new FakeLink();
    const shadow = await open(link, { ...env(), language: "en" });
    await act(async () => {
      link.say({ type: "cookie-help" });
    });
    expect(shadow.textContent).toContain("Grant the Cookie permission and access to this site in extension settings to help with downloads that need sign-in.");
    expect(shadow.querySelector('[role="alert"]')).not.toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(6_000);
    });
    expect(shadow.querySelector('[role="alert"]')).toBeNull();
  });

  it("restarts the cookie-help timeout when a second message arrives five seconds later", async () => {
    vi.useFakeTimers();
    const link = new FakeLink();
    const shadow = await open(link, { ...env(), language: "en" });
    await act(async () => {
      link.say({ type: "cookie-help" });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    await act(async () => {
      link.say({ type: "cookie-help" });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    expect(shadow.querySelector('[role="alert"]')).not.toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(shadow.querySelector('[role="alert"]')).toBeNull();
  });

  it("hides hand-back for a POST, a one-time link, or a missing link", async () => {
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show({ method: "POST" }));
    });
    expect(shadow.textContent).not.toContain("Để trình duyệt tải");
    await act(async () => {
      link.say(show({ method: "GET", once: true }));
    });
    expect(shadow.textContent).not.toContain("Để trình duyệt tải");
    await act(async () => {
      link.say(show({ once: false, link: "", name: "" }));
    });
    expect(shadow.textContent).not.toContain("Để trình duyệt tải");
    expect(shadow.textContent).not.toContain("·");
  });

  it("locks hand-back when the revision is missing and keeps Xem usable", async () => {
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show({ revision: null }));
    });
    const buttons = [...shadow.querySelectorAll("button")];
    expect(buttons.map((button) => button.textContent)).toEqual(["Xem", "Để trình duyệt tải"]);
    expect((buttons[1] as HTMLButtonElement).disabled).toBe(true);
    expect((buttons[0] as HTMLButtonElement).disabled).toBe(false);
    await act(async () => {
      link.say(show({ downloadId: "" }));
    });
    const again = [...shadow.querySelectorAll(".notice")].at(-1);
    const view = again?.querySelector("button") as HTMLButtonElement;
    const browser = again?.querySelectorAll("button")[1] as HTMLButtonElement;
    expect(browser.disabled).toBe(true);
    view.click();
    expect(link.sent).toContainEqual({ type: "view", downloadId: "" });
  });

  it("AC3 keeps the notice and locks the engine action when the app cannot be reached", async () => {
    vi.useFakeTimers();
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show());
      link.say({ type: "health", unreachable: true });
      link.say({ type: "health", unreachable: true });
    });
    expect(shadow.textContent).toContain("App không liên lạc được. Không mất gì; thao tác cần app tạm khóa.");
    const browser = [...shadow.querySelectorAll("button")].at(1) as HTMLButtonElement;
    const view = shadow.querySelector("button") as HTMLButtonElement;
    expect(browser.disabled).toBe(true);
    expect(browser.getAttribute("aria-describedby")).toBe("dl_sample-lost");
    expect(view.disabled).toBe(false);
    view.click();
    expect(link.sent).toContainEqual({ type: "view", downloadId: "dl_sample" });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20_000);
    });
    expect(shadow.textContent).toContain("Đang tải bằng app");
  });

  it("gives the notice another six seconds after the app answers again", async () => {
    vi.useFakeTimers();
    let now = 0;
    const link = new FakeLink();
    const shadow = await open(link, env(() => now));
    await act(async () => {
      link.say({ type: "health", unreachable: false });
      link.say(show());
      link.say({ type: "health", unreachable: true });
    });
    now = 20_000;
    await act(async () => {
      link.say({ type: "health", unreachable: false });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_999);
    });
    expect(shadow.textContent).toContain("Đang tải bằng app");
    expect(shadow.textContent).not.toContain("tạm khóa");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(shadow.textContent ?? "").not.toContain("Đang tải bằng app");
  });

  it("hides the notice six seconds after it opens and does not reset that clock", async () => {
    vi.useFakeTimers();
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show());
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4_000);
    });
    await act(async () => {
      link.say({ type: "health", unreachable: false });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(shadow.textContent ?? "").not.toContain("Đang tải bằng app");
  });

  it("stacks two notices, replaces one, and removes the one that was handed back", async () => {
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show());
      link.say(show({ downloadId: "dl_2", name: "other.zip" }));
    });
    expect(shadow.querySelectorAll(".notice")).toHaveLength(2);
    await act(async () => {
      link.say(show({ name: "renamed.msi" }));
      link.say({ type: "hide", downloadId: "missing" });
    });
    expect(shadow.textContent).toContain("renamed.msi");
    expect(shadow.querySelectorAll(".notice")).toHaveLength(2);
    const renamed = [...shadow.querySelectorAll(".notice")].find((node) => node.textContent?.includes("renamed.msi"));
    renamed?.querySelectorAll("button")[1]?.click();
    expect(link.sent).toContainEqual({ type: "browser", downloadId: "dl_sample" });
    await act(async () => {
      link.say({ type: "hide", downloadId: "dl_sample" });
    });
    expect(shadow.textContent).not.toContain("renamed.msi");
    expect(shadow.textContent).toContain("other.zip");
  });

  it("ignores a message that is not a notice", async () => {
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show());
      link.say(null);
      link.say("no");
      link.say({ type: "show", notice: { downloadId: 1 } });
      link.say({ type: "health", unreachable: "yes" });
      link.say({ type: "hide", downloadId: 1 });
      link.say({ type: "nope" });
    });
    expect(shadow.textContent).toContain("Đang tải bằng app");
  });

  it("AC4 puts the controls in reading order and axe reports nothing", async () => {
    const link = new FakeLink();
    const shadow = await open(link);
    await act(async () => {
      link.say(show());
    });
    const buttons = [...shadow.querySelectorAll("button")];
    expect(buttons.map((button) => button.textContent)).toEqual(["Xem", "Để trình duyệt tải"]);
    buttons[0]?.focus();
    expect(shadow.activeElement).toBe(buttons[0]);
    buttons[1]?.focus();
    expect(shadow.activeElement).toBe(buttons[1]);
    const result = await axe.run(axeHost(shadow, "light"), { runOnly: { type: "tag", values: AXE_TAGS } });
    expect(result.violations).toEqual([]);
  });

  it("removes the host when the page disconnects and forwards bypass modifier clicks", async () => {
    const link = new FakeLink();
    await open(link);
    document.dispatchEvent(new MouseEvent("click", { altKey: false }));
    document.dispatchEvent(new MouseEvent("click", { altKey: true }));
    expect(link.sent).toContainEqual({ type: "bypass", alt: true, ctrl: false, shift: false });
    await act(async () => {
      link.disconnect();
    });
    expect(document.getElementById("xdl-caught")).toBeNull();
  });

  it("rewrites token selectors onto the shadow host", () => {
    const css = shadowCss("@import 'fonts.css';\n:root { --ink: var(--ink); }\n:root[data-mantine-color-scheme='dark']{}", ".notice{}");
    expect(css).not.toContain("@import");
    expect(css).not.toContain(":root");
    expect(css).toContain(":host[data-mantine-color-scheme='dark']");
    const state = { items: [], lost: false, cookieHelp: false, cookieHelpRevision: 0 };
    expect(applyHostMessage(state, { type: "health", unreachable: false }, env())).toBe(state);
  });
});

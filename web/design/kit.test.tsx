// @vitest-environment happy-dom
import "./test-setup.ts";
import { MantineProvider } from "@mantine/core";
import { render, screen, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { useState, type ReactNode } from "react";
import { expect, test, vi } from "vitest";
import { LanguageProvider } from "./i18n/index.ts";
import { IconAction } from "./IconAction.tsx";
import { Message } from "./Message.tsx";
import {
  Bars,
  Choice,
  Dialog,
  EditButton,
  Facts,
  Line,
  Page,
  Panel,
  Picker,
  Rows,
  Settings,
  Sheet,
  Tag,
} from "./kit.tsx";
import { theme } from "./theme.ts";

function shown(ui: ReactNode, language: "vi" | "en" = "en") {
  return render(
    <LanguageProvider language={language}>
      <MantineProvider theme={theme} env="test">
        {ui}
      </MantineProvider>
    </LanguageProvider>,
  );
}

function Opener(p: { save?: () => Promise<boolean>; sheet?: boolean }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [bad, setBad] = useState(false);
  const Over = p.sheet ? Sheet : Dialog;
  async function save() {
    const ok = p.save ? await p.save() : true;
    setBad(!ok);
    setOpen(!ok);
  }
  return (
    <Page title="Settings page">
      <button onClick={() => setOpen(true)}>Open</button>
      {open && (
        <Over
          title="Rename"
          onClose={() => setOpen(false)}
          footer={<button onClick={() => void save()}>Save</button>}
        >
          {bad && (
            <Message tone="bad" icon={<b>!</b>} title="Not saved">
              The disk is full
            </Message>
          )}
          <input aria-label="Name" value={text} onChange={(e) => setText(e.target.value)} />
          <button>Other</button>
        </Over>
      )}
    </Page>
  );
}

test("AC1: Enter opens a dialog, Tab reaches every control once, Escape gives the focus back", async () => {
  const user = userEvent.setup();
  shown(<Opener />);
  const opener = screen.getByRole("button", { name: "Open" });
  opener.focus();
  await user.keyboard("{Enter}");
  const dialog = await screen.findByRole("dialog", { name: "Rename" });
  const seen: string[] = [];
  for (let step = 0; step < 12; step += 1) {
    await user.tab();
    const now = document.activeElement as HTMLElement;
    const name = now.getAttribute("aria-label") ?? now.textContent ?? "";
    if (seen.includes(name)) {
      break;
    }
    seen.push(name);
    expect(dialog).toContainElement(now);
  }
  expect(new Set(seen).size).toBe(seen.length);
  expect(seen).toEqual(expect.arrayContaining(["Name", "Other", "Save", "Close"]));
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(opener).toHaveFocus();
});

test("AC1: the same holds for a sheet", async () => {
  const user = userEvent.setup();
  shown(<Opener sheet />);
  const opener = screen.getByRole("button", { name: "Open" });
  opener.focus();
  await user.keyboard("{Enter}");
  await screen.findByRole("dialog", { name: "Rename" });
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(opener).toHaveFocus();
});

test("AC2: a failed save keeps the dialog open with the message and the text", async () => {
  const user = userEvent.setup();
  const save = vi.fn().mockResolvedValue(false);
  shown(<Opener save={save} />);
  await user.click(screen.getByRole("button", { name: "Open" }));
  await user.type(await screen.findByRole("textbox", { name: "Name" }), "report.zip");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(save).toHaveBeenCalledOnce();
  expect(screen.getByRole("dialog", { name: "Rename" })).toBeInTheDocument();
  expect(screen.getByRole("alert")).toHaveTextContent("The disk is full");
  expect(screen.getByRole("textbox", { name: "Name" })).toHaveValue("report.zip");
});

test("a saved dialog closes", async () => {
  const user = userEvent.setup();
  shown(<Opener save={() => Promise.resolve(true)} />);
  await user.click(screen.getByRole("button", { name: "Open" }));
  await user.click(await screen.findByRole("button", { name: "Save" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("the close button is named in the language of the page", async () => {
  const user = userEvent.setup();
  shown(<Opener />, "vi");
  await user.click(screen.getByRole("button", { name: "Open" }));
  await user.click(await screen.findByRole("button", { name: "Đóng" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a dialog without footer has no footer area", async () => {
  shown(
    <Dialog title="Plain" onClose={() => undefined}>
      <p>body</p>
    </Dialog>,
  );
  await screen.findByRole("dialog", { name: "Plain" });
  expect(document.querySelector(".over-foot")).toBeNull();
});

test("a dialog is 560 wide unless it asks for more", async () => {
  shown(
    <Dialog title="Wide" size={620} onClose={() => undefined}>
      <p>body</p>
    </Dialog>,
  );
  await screen.findByRole("dialog", { name: "Wide" });
  expect(document.querySelector(".mantine-Modal-root")?.getAttribute("style")).toContain("--modal-size: calc(38.75rem");
});

test("Page is a named region with a head, a hint and actions", () => {
  shown(
    <Page title="Downloads" hint="All of them" actions={<button>Add</button>} wide>
      <p>content</p>
    </Page>,
  );
  const region = screen.getByRole("region", { name: "Downloads" });
  expect(region).toHaveAttribute("tabindex", "0");
  expect(within(region).getByRole("heading", { level: 1 })).toHaveTextContent("Downloads");
  expect(within(region).getByText("All of them")).toBeInTheDocument();
  expect(within(region).getByRole("button", { name: "Add" })).toBeInTheDocument();
  expect(document.querySelector(".page-wide")).not.toBeNull();
});

test("Page without hint, actions or width has only the title", () => {
  shown(<Page title="Plain">x</Page>);
  expect(document.querySelector(".page-head p")).toBeNull();
  expect(document.querySelector(".acts")).toBeNull();
  expect(document.querySelector(".page-wide")).toBeNull();
});

test("Panel shows its head only when it has something for it", () => {
  const { unmount } = shown(
    <Panel title="Speed" hint="Now" actions={<button>Reset</button>} flush>
      body
    </Panel>,
  );
  expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent("Speed");
  expect(screen.getByText("Now")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Reset" })).toBeInTheDocument();
  expect(document.querySelector(".panel-flush")).not.toBeNull();
  unmount();
  shown(<Panel>bare</Panel>);
  expect(document.querySelector(".panel-head")).toBeNull();
  expect(document.querySelector(".panel-flush")).toBeNull();
});

test("Panel with only actions or only a title", () => {
  const { unmount } = shown(<Panel actions={<button>Go</button>}>x</Panel>);
  expect(document.querySelector(".panel-head h2")).toBeNull();
  expect(document.querySelector(".panel-head p")).toBeNull();
  unmount();
  shown(<Panel title="T">x</Panel>);
  expect(document.querySelector(".panel-head .acts")).toBeNull();
});

test("Facts lists term and value pairs", () => {
  shown(<Facts items={[["Size", "41.8 MB"], ["Left", <b key="x">3 s</b>]]} />);
  expect(screen.getByText("Size").tagName).toBe("DT");
  expect(screen.getByText("41.8 MB").tagName).toBe("DD");
  expect(screen.getByText("3 s")).toBeInTheDocument();
});

test("Rows draws one labelled table and names the empty actions column", () => {
  shown(
    <Rows
      label="Mirrors"
      items={[{ n: "a" }, { n: "b" }]}
      empty={<p>none</p>}
      columns={[
        { id: "n", title: "Name", cell: (r) => r.n },
        { id: "x", title: "", cell: () => <button>Go</button> },
      ]}
    />,
  );
  const box = screen.getByRole("region", { name: "Mirrors" });
  expect(box).toHaveAttribute("tabindex", "0");
  expect(within(box).getAllByRole("row")).toHaveLength(3);
  expect(within(box).getByRole("columnheader", { name: "Name" })).toBeInTheDocument();
  expect(within(box).getByRole("columnheader", { name: "Actions" })).toBeInTheDocument();
  expect(within(box).getAllByRole("button", { name: "Go" })).toHaveLength(2);
  expect(within(box).getByText("a")).toHaveAttribute("data-h", "Name");
  expect(screen.queryByText("none")).toBeNull();
});

test("Rows shows the empty part when there is nothing to list", () => {
  shown(<Rows label="Mirrors" items={[]} empty={<p>none</p>} columns={[{ id: "n", title: "Name", cell: () => null }]} />);
  expect(screen.getByText("none")).toBeInTheDocument();
  expect(screen.queryByRole("table")).toBeNull();
});

test("Settings rows name their control and hide nothing", () => {
  shown(
    <Settings
      items={[
        { id: "a", label: "Tries", hint: "How often", control: <input aria-label="Tries" /> },
        { id: "b", label: "Folder", control: <input aria-label="Folder" /> },
      ]}
    />,
  );
  expect(screen.getByText("How often")).toBeInTheDocument();
  expect(screen.getAllByText("Tries")).toHaveLength(1);
  expect(screen.getByRole("textbox", { name: "Folder" })).toBeInTheDocument();
  expect(document.querySelectorAll(".setting-hint")).toHaveLength(1);
});

test("Choice is a radio that can be picked by keyboard", async () => {
  const user = userEvent.setup();
  const pick = vi.fn();
  const { rerender } = shown(<Choice on={false} title="Fast" text="Uses more" icon={<i>*</i>} onPick={pick} />);
  const radio = screen.getByRole("radio", { name: /Fast/ });
  expect(radio).toHaveAttribute("aria-checked", "false");
  expect(screen.getByText("Uses more")).toBeInTheDocument();
  radio.focus();
  await user.keyboard("{Enter}");
  expect(pick).toHaveBeenCalledOnce();
  rerender(
    <LanguageProvider language="en">
      <MantineProvider theme={theme} env="test">
        <Choice on title="Fast" onPick={pick} />
      </MantineProvider>
    </LanguageProvider>,
  );
  expect(screen.getByRole("radio")).toHaveAttribute("aria-checked", "true");
  expect(document.querySelector(".tick-on")).not.toBeNull();
});

test("Picker selects, selects folders with their children and reports the choice", async () => {
  const user = userEvent.setup();
  const changed = vi.fn();
  shown(
    <Picker
      label="Files"
      onChange={changed}
      items={[
        { name: "dir", info: "2 files", folder: true },
        { name: "dir/a", info: "1 MB", depth: 1, note: "new" },
        { name: "dir/b", info: "2 MB", depth: 1, on: false },
        { name: "z", info: "3 MB" },
      ]}
    />,
  );
  const group = screen.getByRole("group", { name: "Files" });
  expect(within(group).getByText("3 / 4")).toBeInTheDocument();
  expect(within(group).getByText("new")).toBeInTheDocument();
  await user.click(within(group).getByRole("checkbox", { name: "dir" }));
  expect(within(group).getByText("1 / 4")).toBeInTheDocument();
  expect(changed).toHaveBeenLastCalledWith([3]);
  await user.click(within(group).getByRole("checkbox", { name: "dir" }));
  expect(within(group).getByText("4 / 4")).toBeInTheDocument();
  await user.click(within(group).getByRole("checkbox", { name: "z" }));
  expect(changed).toHaveBeenLastCalledWith([0, 1, 2]);
  const all = within(group).getByRole("checkbox", { name: "Select all" });
  await user.click(all);
  expect(within(group).getByText("4 / 4")).toBeInTheDocument();
  await user.click(all);
  expect(within(group).getByText("0 / 4")).toBeInTheDocument();
  expect(changed).toHaveBeenLastCalledWith([]);
});

test("Picker keeps going when a folder is the last item", async () => {
  const user = userEvent.setup();
  shown(<Picker label="Files" onChange={() => undefined} items={[{ name: "x", info: "", depth: 1 }, { name: "dir", info: "", folder: true }]} />);
  await user.click(screen.getByRole("checkbox", { name: "dir" }));
  expect(screen.getByText("1 / 2")).toBeInTheDocument();
});

test("Picker renders a rich label node alongside string labels and accepts a stable item id", async () => {
  const user = userEvent.setup();
  const changed = vi.fn();
  shown(
    <Picker
      label="Media"
      onChange={changed}
      items={[
        {
          id: "img-0",
          name: "photo.jpg",
          label: (
            <span>
              <img src="/thumb.png" alt="" />
              <span>photo.jpg</span>
            </span>
          ),
          info: "50 KB",
        },
        { name: "readme.txt", info: "1 KB" },
      ]}
    />,
  );
  const group = screen.getByRole("group", { name: "Media" });
  const img = group.querySelector("img");
  expect(img).not.toBeNull();
  expect(img?.getAttribute("src")).toBe("/thumb.png");
  const photo = within(group).getByRole("checkbox", { name: "photo.jpg" });
  const readme = within(group).getByRole("checkbox", { name: "readme.txt" });
  expect(photo).toBeChecked();
  expect(readme).toBeChecked();
  await user.click(photo);
  expect(changed).toHaveBeenLastCalledWith([1]);
  expect(photo).not.toBeChecked();
});

test("Picker supports controlled selection via chosen", async () => {
  const user = userEvent.setup();
  const reported = vi.fn();
  function Controlled() {
    const [chosen, setChosen] = useState<number[]>([1]);
    return (
      <>
        <button onClick={() => setChosen([0, 1])}>Reset</button>
        <Picker
          label="Controlled"
          chosen={chosen}
          onChange={(next) => {
            reported(next);
            setChosen(next);
          }}
          items={[
            { id: 10, name: "a.zip", info: "1 MB" },
            { id: 20, name: "b.zip", info: "2 MB" },
          ]}
        />
      </>
    );
  }
  shown(<Controlled />);
  const group = screen.getByRole("group", { name: "Controlled" });
  expect(within(group).getByText("1 / 2")).toBeInTheDocument();
  expect(within(group).getByRole("checkbox", { name: "a.zip" })).not.toBeChecked();
  expect(within(group).getByRole("checkbox", { name: "b.zip" })).toBeChecked();
  await user.click(within(group).getByRole("checkbox", { name: "a.zip" }));
  expect(reported).toHaveBeenLastCalledWith([0, 1]);
  expect(within(group).getByText("2 / 2")).toBeInTheDocument();
  await user.click(within(group).getByRole("checkbox", { name: "Select all" }));
  expect(reported).toHaveBeenLastCalledWith([]);
  expect(within(group).getByText("0 / 2")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Reset" }));
  expect(within(group).getByText("2 / 2")).toBeInTheDocument();
});

test("Line draws its top value and a figure name", () => {
  shown(<Line label="Speed" values={[1, 4, 2]} unit="MB/s" />);
  const figure = screen.getByRole("figure", { name: "Speed" });
  expect(figure).toHaveTextContent("5 MB/s");
  expect(figure.querySelector("svg")).toHaveStyle({ height: "120px" });
});

test("Line copes with one value and an own height", () => {
  shown(<Line label="One" values={[0]} unit="x" height={60} />);
  expect(screen.getByRole("figure", { name: "One" })).toHaveTextContent("1 x");
});

test("Bars scale to the biggest value and take an own colour", () => {
  shown(<Bars unit="MB" items={[["a", 50], ["b", 100, "var(--route-1)"]]} />);
  const tracks = document.querySelectorAll(".bar-track i");
  expect(tracks[0]?.getAttribute("style")).toContain("width: 50%");
  expect(tracks[0]?.getAttribute("style")).toContain("var(--accent)");
  expect(tracks[1]?.getAttribute("style")).toContain("width: 100%");
  expect(tracks[1]?.getAttribute("style")).toContain("var(--route-1)");
  expect(screen.getByText("100 MB")).toBeInTheDocument();
});

test("Tag has a tone", () => {
  const { unmount } = shown(<Tag>plain</Tag>);
  expect(screen.getByText("plain")).toHaveClass("tag-plain");
  unmount();
  shown(<Tag tone="bad">bad</Tag>);
  expect(screen.getByText("bad")).toHaveClass("tag-bad");
});

test("EditButton names what it edits and calls back", async () => {
  const user = userEvent.setup();
  const edit = vi.fn();
  shown(<EditButton name="Night rule" onEdit={edit} />);
  await user.click(screen.getByRole("button", { name: "Edit: Night rule" }));
  expect(edit).toHaveBeenCalledOnce();
});

test("Message is an alert only when it is bad", () => {
  const { unmount } = shown(
    <Message icon={<i>i</i>} title="Nothing here" actions={<button>Add</button>}>
      Add the first one
    </Message>,
  );
  expect(screen.getByRole("status")).toHaveTextContent("Nothing here");
  expect(screen.getByRole("button", { name: "Add" })).toBeInTheDocument();
  unmount();
  shown(
    <Message tone="bad" icon={<i>i</i>} title="Offline">
      Lost
    </Message>,
  );
  expect(screen.getByRole("alert")).toHaveTextContent("Offline");
  expect(document.querySelector(".message-actions")).toBeNull();
});

test("IconAction always has a name, with a tooltip or with a plain title", async () => {
  const user = userEvent.setup();
  const click = vi.fn();
  const { unmount } = shown(
    <IconAction label="Pause" onClick={click}>
      <i>p</i>
    </IconAction>,
  );
  const button = screen.getByRole("button", { name: "Pause" });
  expect(button).not.toHaveAttribute("title");
  await user.click(button);
  expect(click).toHaveBeenCalledOnce();
  unmount();
  shown(
    <IconAction label="Stop" light>
      <i>s</i>
    </IconAction>,
  );
  expect(screen.getByRole("button", { name: "Stop" })).toHaveAttribute("title", "Stop");
});

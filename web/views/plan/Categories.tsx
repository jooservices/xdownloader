import { Button, NumberInput, Select, TextInput } from "@mantine/core";
import { Glyph } from "@xdownloader/blocks/Glyph.tsx";
import {
  createCategory, deleteCategory, deleteTag, moduleTarget, updateCategory, useCategoryBoard, useConnection, useRoots, useSetting, useTagBoard,
  type Category, type CategoryBoard, type CategoryInput, type Root, type Saved,
} from "@xdownloader/data";
import { expand, type Words } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Dialog, EditButton, Page, Panel } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import { useRef, useState, type JSX } from "react";
import { Offline, Unreadable } from "../downloads/ListStates.tsx";
import "./Categories.css";

const SAMPLE: Words = { kind: "Video", year: "2026", month: "12", site: "media.xiph.org", name: "Tears of Steel 1080p.mkv" };
const SAMPLE_NAME = "Tears of Steel 1080p.mkv";

function rootsPath(category: Category, roots: Root[]): string {
  return roots.find((root) => root.id === category.root)?.path ?? category.root;
}

function joinPath(root: string, folder: string, name = ""): string {
  const slash = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  const cleanRoot = root.replace(/[\\/]+$/, "");
  const suffix = [folder.replace(/^[\\/]+/, "").replaceAll("/", slash), name].filter(Boolean).join(slash);
  if (cleanRoot === "") return `${slash}${suffix}`;
  return suffix === "" ? cleanRoot : `${cleanRoot}${slash}${suffix}`;
}

function sampleWords(name: string): Words {
  return { ...SAMPLE, kind: name };
}

function folderPath(category: Category, roots: Root[]): string {
  const expanded = expand(category.pattern, sampleWords(category.name));
  const folder = "path" in expanded ? expanded.path.split("/").filter(Boolean)[0] ?? "" : "";
  return joinPath(rootsPath(category, roots), folder);
}

function examplePath(category: Category, root: string, pattern: string, t: ReturnType<typeof useText>): string {
  const expanded = expand(pattern, sampleWords(category.name));
  if ("outside" in expanded) return t("categories.pattern_outside");
  if ("unknownWord" in expanded) return t("categories.pattern_unknown", { word: expanded.unknownWord });
  return joinPath(root, expanded.path, SAMPLE_NAME);
}

function matchText(category: Category, t: ReturnType<typeof useText>): string {
  const values = [...category.extensions, ...category.sites];
  return values.length > 0 ? values.join(", ") : t("categories.no_matches");
}

function Loading(): JSX.Element {
  const t = useText();
  return (
    <div className="category-ghosts" role="status" aria-label={t("list.loading")}>
      <div />
      <div />
      <div />
    </div>
  );
}

function splitList(value: string): string[] {
  return value.split(",").map((entry) => entry.trim()).filter(Boolean);
}

type EditorProps = {
  category: Category | undefined;
  roots: Root[];
  nextPosition: number;
  off: boolean;
  close(): void;
  report(saved: Saved): void;
};

function saveCategory(category: Category | undefined, fields: CategoryInput): Promise<Saved> {
  return category === undefined ? createCategory(fields) : updateCategory(category.id, fields);
}

function categoryFields(category: Category | undefined, roots: Root[], nextPosition: number): CategoryInput {
  if (category !== undefined) {
    return {
      name: category.name,
      extensions: category.extensions,
      sites: category.sites,
      root: category.root,
      pattern: category.pattern,
      position: category.position,
    };
  }
  return { name: "", extensions: [], sites: [], root: roots[0]?.id ?? "", pattern: "{loại}", position: nextPosition };
}

function rootChoices(roots: Root[], category: Category | undefined): { value: string; label: string }[] {
  const choices = roots.map((item) => ({ value: item.id, label: item.path }));
  if (category === undefined) return choices;
  if (choices.some((item) => item.value === category.root)) return choices;
  return [{ value: category.root, label: category.root }, ...choices];
}

function categoryReady(fields: CategoryInput): boolean {
  return fields.name.trim() !== "" && fields.root !== "";
}

function closeWhenSaved(saved: Saved, close: () => void): void {
  if (saved.kind === "saved") close();
}

function CategoryEditor(p: EditorProps): JSX.Element {
  const t = useText();
  return (
    <Dialog
      title={p.category === undefined ? t("categories.dialog_create") : t("categories.dialog_edit")}
      onClose={p.close}
    >
      <CategoryForm {...p} />
      <CategoryDelete category={p.category} off={p.off} close={p.close} report={p.report} />
    </Dialog>
  );
}

function CategoryForm(p: EditorProps): JSX.Element {
  const t = useText();
  const [fields, setFields] = useState(() => categoryFields(p.category, p.roots, p.nextPosition));
  const [busy, setBusy] = useState(false);

  function updateField<Key extends keyof CategoryInput>(key: Key, value: CategoryInput[Key]): void {
    setFields((old) => ({ ...old, [key]: value }));
  }

  async function save(): Promise<void> {
    setBusy(true);
    const saved = await saveCategory(p.category, fields);
    p.report(saved);
    setBusy(false);
    closeWhenSaved(saved, p.close);
  }

  const choices = rootChoices(p.roots, p.category);
  const unavailable = p.off || busy;
  const disableSave = unavailable || !categoryReady(fields);
  const disableRoot = unavailable || choices.length === 0;
  return (
    <>
      <TextInput data-autofocus label={t("categories.name")} value={fields.name} disabled={unavailable} onChange={(event) => updateField("name", event.currentTarget.value)} />
      <TextInput label={t("categories.extensions")} value={fields.extensions.join(", ")} disabled={unavailable} onChange={(event) => updateField("extensions", splitList(event.currentTarget.value))} />
      <TextInput label={t("categories.sites")} value={fields.sites.join(", ")} disabled={unavailable} onChange={(event) => updateField("sites", splitList(event.currentTarget.value))} />
      <Select clearable clearButtonProps={{ "aria-label": t("categories.clear_root"), "aria-hidden": false }} label={t("categories.root")} data={choices} value={fields.root || null} disabled={disableRoot} onChange={(value) => updateField("root", value ?? "")} />
      <TextInput label={t("categories.pattern")} value={fields.pattern} disabled={unavailable} onChange={(event) => updateField("pattern", event.currentTarget.value)} />
      <div className="category-editor-footer">
        <Button variant="default" disabled={busy} onClick={p.close}>{t("categories.cancel")}</Button>
        <Button disabled={disableSave} onClick={() => void save()}>{t("categories.save")}</Button>
      </div>
    </>
  );
}

function CategoryDelete(p: { category: Category | undefined; off: boolean; close(): void; report(saved: Saved): void }): JSX.Element | null {
  const t = useText();
  const [busy, setBusy] = useState(false);
  const category = p.category;
  if (category === undefined) return null;
  const categoryId = category.id;

  async function remove(): Promise<void> {
    setBusy(true);
    const saved = await deleteCategory(categoryId);
    p.report(saved);
    setBusy(false);
    if (saved.kind === "saved") p.close();
  }

  return (
    <div className="category-delete">
      <p>{t("categories.delete_hint")}</p>
      <Button className="category-delete-button" variant="default" disabled={p.off || busy} onClick={() => void remove()}>{t("categories.delete")}</Button>
    </div>
  );
}

function PatternPanel(p: { category: Category | undefined; roots: Root[]; off: boolean; report(saved: Saved): void }): JSX.Element {
  const t = useText();
  const [draft, setDraft] = useState<{ id: string; value: string }>();
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);
  const value = p.category ? (draft?.id === p.category.id ? draft.value : p.category.pattern) : "";
  const root = p.category ? rootsPath(p.category, p.roots) : "";
  const category = p.category;

  async function commit(): Promise<void> {
    if (!p.category || value === p.category.pattern || inFlight.current || p.off) return;
    inFlight.current = true;
    setBusy(true);
    const saved = await updateCategory(p.category.id, { pattern: value });
    p.report(saved);
    inFlight.current = false;
    setBusy(false);
  }

  return (
    <Panel title={t("categories.folder_title")}>
      {category ? (
        <>
          <TextInput
            className="category-pattern-input"
            aria-label={`${t("categories.pattern")}: ${category.name}`}
            label={t("categories.pattern")}
            description="{loại} {năm} {tháng} {trang} {tên}"
            value={value}
            disabled={p.off || busy}
            onChange={(event) => setDraft({ id: category.id, value: event.currentTarget.value })}
            onBlur={() => void commit()}
            onKeyDown={(event) => event.key === "Enter" && void commit()}
          />
          <pre className="category-preview" tabIndex={0}>{examplePath(category, root, value, t)}</pre>
        </>
      ) : (
        <p className="category-empty-pattern">{t("categories.pattern_empty")}</p>
      )}
    </Panel>
  );
}

function Retention(p: { off: boolean; report(saved: Saved): void }): JSX.Element {
  const t = useText();
  const setting = useSetting<number>(moduleTarget("library"), "remove_after_days");
  const [typed, setTyped] = useState<number | string>();
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);

  async function commit(): Promise<void> {
    if (typed === undefined || typed === "" || typed === setting.value || p.off || !setting.ready || inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    const saved = await setting.save(Number(typed));
    p.report(saved);
    if (saved.kind === "saved") setTyped(undefined);
    inFlight.current = false;
    setBusy(false);
  }

  return (
    <div className="category-retention">
      <NumberInput
        label={t("categories.retention")}
        value={typed ?? setting.value ?? 0}
        min={0}
        step={1}
        suffix={` ${t("categories.days")}`}
        disabled={p.off || !setting.ready || busy}
        onChange={setTyped}
        onBlur={() => void commit()}
        onKeyDown={(event) => event.key === "Enter" && void commit()}
      />
    </div>
  );
}

function TagsPanel(p: { off: boolean; report(saved: Saved): void }): JSX.Element {
  const t = useText();
  const board = useTagBoard();
  const [busy, setBusy] = useState<string>();

  async function remove(name: string): Promise<void> {
    setBusy(name);
    const saved = await deleteTag(name);
    p.report(saved);
    if (saved.kind === "saved") board.reload();
    setBusy(undefined);
  }

  let content: JSX.Element;
  if (board.status === "loading") {
    content = <div role="status" aria-label={t("list.loading")} className="category-tag-wait" />;
  } else if (board.status === "failed") {
    content = <p className="category-inline-error" role="status">{t("list.failed_text", { code: "engine.unreachable" })}</p>;
  } else if (board.tags.length === 0) {
    content = <p className="category-inline-empty">{t("categories.tags_empty")}</p>;
  } else {
    content = (
      <div className="category-tags" role="group" aria-label={t("categories.tags")}>
        {board.tags.map((tag) => (
          <span className="category-tag" key={tag.name}>
            {tag.name}
            <button type="button" aria-label={t("categories.tag_delete", { name: tag.name })} disabled={p.off || busy !== undefined} onClick={() => void remove(tag.name)}>×</button>
          </span>
        ))}
      </div>
    );
  }

  return (
    <Panel title={t("categories.tags")}>
      {content}
      <Retention off={p.off} report={p.report} />
    </Panel>
  );
}

type ContentProps = {
  categories: Category[];
  roots: Root[];
  edit(category: Category): void;
};

function CategoryTable(p: ContentProps): JSX.Element {
  const t = useText();
  const rows = [...p.categories].sort((a, b) => a.position - b.position);
  const empty = <Message icon={<Glyph name="inbox" size={44} />} title={t("categories.empty_title")}>{t("categories.empty_text")}</Message>;
  if (rows.length === 0) return <div className="category-table-empty">{empty}</div>;
  return (
    <div className="category-table-wrap">
      <table className="category-table" aria-label={t("categories.list_label")}>
        <thead><tr>
          <th scope="col">{t("categories.col_name")}</th>
          <th scope="col">{t("categories.col_matches")}</th>
          <th scope="col">{t("categories.col_root")}</th>
          <th scope="col"><span className="category-visually-hidden">{t("categories.edit_column")}</span></th>
        </tr></thead>
        <tbody>{rows.map((category) => (
          <tr key={category.id}>
            <th scope="row">{category.name}</th>
            <td data-label={t("categories.col_matches")}>{matchText(category, t)}</td>
            <td data-label={t("categories.col_root")}>{folderPath(category, p.roots)}</td>
            <td><EditButton name={category.name} onEdit={() => p.edit(category)} /></td>
          </tr>
        ))}</tbody>
      </table>
    </div>
  );
}

function messageOf(saved: Saved, t: ReturnType<typeof useText>): string {
  if (saved.kind === "saved") return "";
  if (saved.kind === "conflict") return t("categories.conflict");
  return t("categories.failed", { code: saved.code });
}

function CategoryStack(p: {
  board: CategoryBoard;
  categories: Category[];
  selected: Category | undefined;
  roots: Root[];
  off: boolean;
  report(saved: Saved): void;
  edit(category: Category): void;
}): JSX.Element {
  if (p.board.status === "loading") return <Loading />;
  if (p.board.status === "failed") return <Unreadable code="engine.unreachable" retry={p.board.reload} />;
  return (
    <>
      <Panel flush><CategoryTable categories={p.categories} roots={p.roots} edit={p.edit} /></Panel>
      <PatternPanel category={p.selected} roots={p.roots} off={p.off} report={p.report} />
      <TagsPanel off={p.off} report={p.report} />
    </>
  );
}

/** V35: category rules, their folder pattern, global tags, and completed-item retention. */
export function Categories(): JSX.Element {
  const t = useText();
  const connection = useConnection();
  const board = useCategoryBoard();
  const roots = useRoots();
  const [selectedId, setSelectedId] = useState<string>();
  const [editing, setEditing] = useState<Category | "new">();
  const [notice, setNotice] = useState("");
  const off = connection.state !== "open";
  const categories = [...board.categories].sort((a, b) => a.position - b.position);
  const selected = categories.find((item) => item.id === selectedId) ?? categories[0];

  function report(saved: Saved): void {
    setNotice(messageOf(saved, t));
    if (saved.kind === "saved") board.reload();
  }

  const add = board.status === "ready" && !off ? (
    <Button leftSection={<Glyph name="plus" size={17} />} onClick={() => setEditing("new")}>{t("categories.add")}</Button>
  ) : undefined;
  const edit = (category: Category) => {
    setSelectedId(category.id);
    setEditing(category);
  };

  return (
    <Page title={t("categories.title")} hint={t("categories.hint")} actions={add} wide>
      {notice !== "" && <p className="category-notice" role="alert">{notice}</p>}
      {off && <Offline retry={connection.retry} />}
      <div className="category-stack" hidden={off}>
        <CategoryStack board={board} categories={categories} selected={selected} roots={roots} off={off} report={report} edit={edit} />
      </div>
      {editing !== undefined && (
        <CategoryEditor
          category={editing === "new" ? undefined : editing}
          roots={roots}
          nextPosition={categories.length}
          off={off}
          close={() => setEditing(undefined)}
          report={report}
        />
      )}
    </Page>
  );
}

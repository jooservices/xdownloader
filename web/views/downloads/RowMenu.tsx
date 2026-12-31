import { ActionIcon, Menu } from "@mantine/core";
import {
  IconArrowsMove, IconCopy, IconDeviceDesktopDown, IconDots, IconExternalLink, IconFileText, IconFlame,
  IconFolderOpen, IconInfoCircle, IconPlayerPause, IconPlayerPlay, IconRefresh, IconSend, IconSettings,
  IconShieldCheck, IconStack2, IconTrash,
} from "@tabler/icons-react";
import { useState, type JSX, type ReactNode } from "react";
import { useNavigate } from "react-router";
import { actionsFor } from "@xdownloader/blocks/RowMenu.tsx";
import type { RowAction } from "@xdownloader/blocks/types.ts";
import {
  askToVerify, useCapabilities, useChange, useConnection, useQueues, useRowActions,
  type Download, type DownloadChange, type Outcome,
} from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { Message } from "@xdownloader/design/Message";
import { groupsOf, outcomeOf } from "./menu-model.ts";

/** What needs a view of its own: V38 folder, V44 device, V28 remove. The menu only says which one was asked for. */
export type Ask = "move" | "send" | "remove";

type Run = (item: Download) => Promise<Outcome> | void;
const DONE: Outcome = { kind: "done" };
const SIZE = 17;
const ICONS: Record<Exclude<RowAction, "queue">, ReactNode> = {
  open: <IconFileText size={SIZE} />,
  open_folder: <IconFolderOpen size={SIZE} />,
  download_here: <IconDeviceDesktopDown size={SIZE} />,
  details: <IconInfoCircle size={SIZE} />,
  urgent: <IconFlame size={SIZE} />,
  settings: <IconSettings size={SIZE} />,
  pause: <IconPlayerPause size={SIZE} />,
  resume: <IconPlayerPlay size={SIZE} />,
  copy_link: <IconCopy size={SIZE} />,
  open_page: <IconExternalLink size={SIZE} />,
  again: <IconRefresh size={SIZE} />,
  move: <IconArrowsMove size={SIZE} />,
  send: <IconSend size={SIZE} />,
  remove: <IconTrash size={SIZE} />,
  verify: <IconShieldCheck size={SIZE} />,
};

async function copy(text: string): Promise<Outcome> {
  try {
    await navigator.clipboard.writeText(text);
    return DONE;
  } catch {
    return { kind: "failed", code: "clipboard.denied" };
  }
}

function Lost() {
  const t = useText();
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t("connection.lost")}>
      {t("connection.lost_text")}
    </Message>
  );
}

function tellOpen(address: string): void {
  window.open(address, "_blank", "noopener");
}

/** The three-dot menu of one download: only the actions that apply to its state and to this computer. */
export function DownloadMenu(p: { item: Download; open?: boolean; onAsk?(kind: Ask, item: Download): void }): JSX.Element {
  const t = useText();
  const navigate = useNavigate();
  const acts = useRowActions();
  const queues = useQueues();
  const send = useChange(p.item.id);
  const off = useConnection().state !== "open";
  const [problem, setProblem] = useState<string>();
  const [noExtension, setNoExtension] = useState(false);
  const patch = async (change: DownloadChange) => outcomeOf(await send(change));
  const ask = (kind: Ask): Run => (item) => void p.onAsk?.(kind, item);
  const RUNS: Record<Exclude<RowAction, "queue">, Run> = {
    open: (i) => acts.open(i.id, "file"),
    open_folder: (i) => acts.open(i.id, "folder"),
    download_here: (i) => void tellOpen(`/api/v1/downloads/${i.id}/content`),
    details: (i) => void navigate(`/downloads/${i.id}/overview`),
    urgent: (i) => patch({ plan: { ...i.plan, priority: 1 } }),
    settings: (i) => void navigate(`/downloads/${i.id}/settings`),
    pause: () => patch({ desired_state: "paused" }),
    resume: () => patch({ desired_state: "running" }),
    copy_link: (i) => copy(i.url),
    open_page: (i) => void tellOpen(i.page_url as string),
    again: (i) => acts.again(i),
    move: ask("move"),
    send: ask("send"),
    remove: ask("remove"),
    verify: async (i) => {
      const asked = await askToVerify(i.id);
      setNoExtension(asked === "no_extension");
      return DONE;
    },
  };
  async function run(start: () => Promise<Outcome> | void) {
    setProblem(undefined);
    const outcome = await start();
    if (outcome?.kind === "failed") {
      setProblem(t("menu.failed", { code: outcome.code }));
    }
  }
  const item = (action: Exclude<RowAction, "queue">) => (
    <Menu.Item
      key={action}
      leftSection={ICONS[action]}
      {...(action === "remove" ? { color: "var(--bad)" } : {})}
      disabled={off}
      onClick={() => void run(() => RUNS[action](p.item))}
    >
      {t(`action.${action}`)}
    </Menu.Item>
  );
  const queue = (
    <div key="queue">
      <Menu.Label>{t("action.queue")}</Menu.Label>
      {queues.map((q) => (
        <Menu.Item
          key={q.id}
          leftSection={<IconStack2 size={SIZE} />}
          disabled={off}
          onClick={() => void run(() => patch({ plan: { ...p.item.plan, queue: q.id } }))}
        >
          {q.name}
        </Menu.Item>
      ))}
    </div>
  );
  const groups = groupsOf(actionsFor(p.item, useCapabilities()?.capabilities ?? []), queues.length > 0);
  return (
    <>
      <Menu position="bottom-end" width={250} defaultOpened={p.open === true}>
        <Menu.Target>
          <ActionIcon variant="subtle" aria-haspopup="menu" aria-label={t("menu.more", { name: p.item.name })}>
            <IconDots size={19} stroke={1.6} />
          </ActionIcon>
        </Menu.Target>
        <Menu.Dropdown>
          {groups.map((group, at) => (
            <div key={group[0]}>
              {at > 0 && <Menu.Divider />}
              {group[0] === "queue" ? queue : group.map((action) => item(action as Exclude<RowAction, "queue">))}
            </div>
          ))}
        </Menu.Dropdown>
      </Menu>
      {off && <Lost />}
      {noExtension && <p role="status">{`${t("verify.no_extension_title")}. ${t("verify.no_extension_text")}`}</p>}
      {problem !== undefined && <p role="alert">{problem}</p>}
    </>
  );
}

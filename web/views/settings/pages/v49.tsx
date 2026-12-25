import type { Key } from "@xdownloader/design/i18n";
import type { JSX } from "react";
import type { SettingsPage, SettingsRow } from "../types.ts";
import { core, Count, Flag, Folder, library, Line, main, Pick, torrent } from "./engine-controls.tsx";

const MEGABYTE = 1_000_000;

/** What to do when the name is taken, in the order of the picture. */
const EXISTING: [string, Key][] = [["ask", "settings.downloads.t21"], ["number", "settings.downloads.t22"], ["replace", "settings.downloads.t23"]];
/** The virus scan, in the order of the picture. */
const SCAN: [string, Key][] = [["off", "settings.downloads.t29"], ["clamav", "settings.downloads.t30"], ["auto", "settings.downloads.t31"]];

function row(id: string, label: Key, control: JSX.Element, hint?: Key): SettingsRow {
  return { id: `downloads-${id}`, label, ...(hint !== undefined && { hint }), control };
}

const flag = (id: string, label: Key, target: typeof core, field: string, hint?: Key): SettingsRow => row(id, label, <Flag target={target} field={field} name={label} />, hint);

/** V49, downloads and connections: one control for one field of PATCH /modules/{module}/settings, and the files at once of the main queue. */
export const v49: SettingsPage = {
  id: "downloads",
  title: "settings.downloads.title",
  words: ["settings.downloads.t2", "settings.downloads.t10", "settings.downloads.t18", "settings.downloads.t26", "settings.downloads.t34"],
  groups: [
    {
      title: "settings.downloads.t2",
      rows: [
        row("0-0", "settings.downloads.t3", <Count target={main} field="files_at_once" name="settings.downloads.t3" />),
        row("0-1", "settings.downloads.t4", <Count target={core} field="connections_per_file" name="settings.downloads.t4" automatic />, "settings.downloads.t5"),
        row("0-2", "settings.downloads.t6", <Count target={core} field="bytes_per_sec" name="settings.downloads.t6" unit="settings.downloads.t8" scale={MEGABYTE} automatic />, "settings.downloads.t7"),
        flag("0-3", "settings.downloads.t9", core, "prefetch"),
      ],
    },
    {
      title: "settings.downloads.t10",
      rows: [
        row("1-0", "settings.downloads.t11", <Count target={core} field="tries" name="settings.downloads.t11" />),
        row("1-1", "settings.downloads.t12", <Count target={core} field="longest_pause_seconds" name="settings.downloads.t12" unit="settings.downloads.t13" />),
        flag("1-2", "settings.downloads.t14", core, "replace_slow"),
        flag("1-3", "settings.downloads.t15", core, "slow_file_yields"),
        flag("1-4", "settings.downloads.t16", core, "check_joint", "settings.downloads.t17"),
      ],
    },
    {
      title: "settings.downloads.t18",
      rows: [
        row("2-0", "settings.downloads.t19", <Folder target={core} field="default_root" name="settings.downloads.t19" />),
        row("2-1", "settings.downloads.t20", <Pick target={core} field="on_existing" name="settings.downloads.t20" options={EXISTING} />),
        flag("2-2", "settings.downloads.t24", core, "keep_server_date"),
        row("2-3", "settings.downloads.t25", <Line target={core} field="partial_suffix" name="settings.downloads.t25" />),
      ],
    },
    {
      title: "settings.downloads.t26",
      rows: [
        flag("3-0", "settings.downloads.t27", library, "checksum"),
        row("3-1", "settings.downloads.t28", <Pick target={library} field="scan" name="settings.downloads.t28" options={SCAN} />),
        flag("3-2", "settings.downloads.t32", library, "signature"),
        flag("3-3", "settings.downloads.t33", library, "extract"),
      ],
    },
    {
      title: "settings.downloads.t34",
      rows: [
        flag("4-0", "settings.downloads.t35", core, "http2"),
        flag("4-1", "settings.downloads.t36", core, "http3"),
        flag("4-2", "settings.downloads.t37", core, "browser_like", "settings.downloads.t38"),
        flag("4-3", "settings.downloads.t39", torrent, "open_port"),
      ],
    },
  ],
};

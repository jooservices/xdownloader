import type { JSX } from "react";
import { useParams } from "react-router";
import { useDownload } from "@xdownloader/data";
import { DownloadMenu } from "./RowMenu.tsx";

/** V18 by address: /downloads/:id/menu shows the menu of one download, opened. */
export function MenuPage(): JSX.Element | null {
  const id = useParams<{ id: string }>().id as string;
  const item = useDownload(id);
  return item === undefined ? null : <DownloadMenu key={id} item={item} open />;
}

import type { JSX } from "react";
import { useNavigate, useParams } from "react-router";
import { useDownload } from "@xdownloader/data";
import { removeAddress } from "../add/confirm-model.ts";
import { DownloadMenu, type Ask } from "./RowMenu.tsx";

/** V18 by address: /downloads/:id/menu shows the menu of one download, opened. Remove leads to V28. */
export function MenuPage(): JSX.Element | null {
  const id = useParams<{ id: string }>().id as string;
  const item = useDownload(id);
  const navigate = useNavigate();
  const ask = (kind: Ask) => kind === "remove" && void navigate(removeAddress({ ids: [id] }, 1));
  return item === undefined ? null : <DownloadMenu key={id} item={item} open onAsk={ask} />;
}

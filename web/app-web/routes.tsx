import { Navigate, useParams, type RouteObject } from "react-router";
import { Welcome } from "../views/access/Welcome.tsx";
import { Duplicate } from "../views/add/Duplicate.tsx";
import { ConfirmDelete } from "../views/add/ConfirmDelete.tsx";
import { Finished } from "../views/add/Finished.tsx";
import { AddOne } from "../views/add/AddOne.tsx";
import { AddMany } from "../views/add/AddMany.tsx";
import { PickFiles } from "../views/add/PickFiles.tsx";
import { VideoQuality } from "../views/add/VideoQuality.tsx";
import { MenuPage } from "../views/downloads/MenuPage.tsx";
import { DownloadList } from "../views/downloads/DownloadList.tsx";
import { Mini } from "../views/downloads/Mini.tsx";
import { ColumnsPage } from "../views/downloads/ColumnPicker.tsx";
import { FilterPanel } from "../views/downloads/FilterPanel.tsx";
import { Detail, isTab } from "../views/detail/Detail.tsx";
import { Properties } from "../views/detail/Properties.tsx";
import { Categories } from "../views/plan/Categories.tsx";
import { Countdown } from "../views/plan/Countdown.tsx";
import { Queues } from "../views/plan/Queues.tsx";
import { Browse } from "../views/source/Browse.tsx";
import { SettingsHome } from "../views/settings/SettingsHome.tsx";
import { PaletteRoute } from "./PaletteRoute.tsx";
import { AppFrame } from "./AppFrame.tsx";
import { pages, type PageEntry } from "./pages.ts";

export const HOME = "/downloads";
const SETTINGS = "/settings";
const QUEUES = "/queues";
const CATEGORIES = "/categories";
const BROWSE = "/browse";

function DetailRoute() {
  const { id, tab } = useParams();
  if (id === undefined || !isTab(tab)) {
    return <Navigate to={HOME} replace />;
  }
  return <Detail id={id} tab={tab} />;
}

export function buildRoutes(entries: readonly PageEntry[]): RouteObject[] {
  return [
    {
      element: <AppFrame />,
      children: [
        { path: HOME, element: <DownloadList /> },
        { path: `${HOME}/filter`, element: <FilterPanel /> },
        { path: `${HOME}/columns`, element: <ColumnsPage /> },
        { path: `${HOME}/add`, element: <AddOne /> },
        { path: `${HOME}/add/quality`, element: <VideoQuality /> },
        { path: `${HOME}/add/many`, element: <AddMany /> },
        { path: `${HOME}/add/files`, element: <PickFiles /> },
        { path: `${HOME}/add/duplicate`, element: <Duplicate /> },
        { path: `${HOME}/remove`, element: <ConfirmDelete /> },
        { path: `${HOME}/finished`, element: <Finished /> },
        { path: `${HOME}/palette`, element: <PaletteRoute /> },
        { path: `${HOME}/:id/settings`, element: <Properties /> },
        { path: `${HOME}/:id/menu`, element: <MenuPage /> },
        { path: `${HOME}/:id/:tab`, element: <DetailRoute /> },
        { path: SETTINGS, element: <SettingsHome /> },
        { path: `${SETTINGS}/:page`, element: <SettingsHome /> },
        { path: QUEUES, element: <Queues /> },
        { path: CATEGORIES, element: <Categories /> },
        { path: BROWSE, element: <Browse /> },
        { path: "/schedule", element: null },
        { path: "/schedule/countdown", element: <Countdown /> },
        { path: "/devices", element: null },
        ...entries.filter((entry) => entry.path !== SETTINGS && entry.path !== QUEUES && entry.path !== CATEGORIES && entry.path !== BROWSE).map((entry) => ({ path: entry.path, element: null })),
      ],
    },
    { path: "/mini", element: <Mini /> },
    { path: "/setup", element: <Welcome /> },
    { path: "/sign-in", element: null },
    { path: "*", element: <Navigate to={HOME} replace /> },
  ];
}

export const routes: RouteObject[] = buildRoutes(pages);

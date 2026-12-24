import { Navigate, useParams, type RouteObject } from "react-router";
import { useText } from "@xdownloader/design/i18n";
import { AddOne } from "../views/add/AddOne.tsx";
import { MenuPage } from "../views/downloads/MenuPage.tsx";
import { Detail, isTab } from "../views/detail/Detail.tsx";
import { Properties } from "../views/detail/Properties.tsx";
import { AppFrame } from "./AppFrame.tsx";
import { pages, type PageEntry } from "./pages.ts";

export const HOME = "/downloads";

function List() {
  const t = useText();
  return <p>{t("list.empty")}</p>;
}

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
        { path: HOME, element: <List /> },
        { path: `${HOME}/add`, element: <AddOne /> },
        { path: `${HOME}/:id/settings`, element: <Properties /> },
        { path: `${HOME}/:id/menu`, element: <MenuPage /> },
        { path: `${HOME}/:id/:tab`, element: <DetailRoute /> },
        { path: "/settings/:page", element: null },
        ...entries.map((entry) => ({ path: entry.path, element: null })),
      ],
    },
    { path: "/setup", element: null },
    { path: "/sign-in", element: null },
    { path: "*", element: <Navigate to={HOME} replace /> },
  ];
}

export const routes: RouteObject[] = buildRoutes(pages);

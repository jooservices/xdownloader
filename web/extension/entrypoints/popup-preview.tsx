import "./popup-preview-chrome.ts";
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { NotCaught } from "./popup/NotCaught.tsx";

/** The V69 popup with sample data (see popup-preview-chrome.ts), for tools that open it as a page: check-views. */
const app = document.querySelector<HTMLDivElement>("#app");
if (app !== null) createRoot(app).render(createElement(NotCaught));

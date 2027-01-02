import "./popup-downloads-preview-chrome.ts";
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { PopupDownloads } from "../popup/PopupDownloads.tsx";

/** The V65 popup with sample data (see popup-downloads-preview-chrome.ts), for check-views. */
const app = document.querySelector<HTMLDivElement>("#app");
if (app !== null) createRoot(app).render(createElement(PopupDownloads));

import "./popup-media-preview-chrome.ts";
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { PopupMedia } from "../popup/PopupMedia.tsx";

/** The V66 media popup with sample data (see popup-media-preview-chrome.ts), for check-views. */
const app = document.querySelector<HTMLDivElement>("#app");
if (app !== null) createRoot(app).render(createElement(PopupMedia));

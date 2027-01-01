import "./player-button-preview-chrome.ts";
import { useEffect, type JSX } from "react";
import { createRoot } from "react-dom/client";
import { language, useColorScheme } from "../popup/shared.tsx";
import { PlayerButton } from "./player-button.content.tsx";
import "./player-button-preview.css";

function PlayGlyph(): JSX.Element {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M6 4v16a1 1 0 0 0 1.524.852l13-8a1 1 0 0 0 0-1.704l-13-8a1 1 0 0 0-1.524.852z" />
    </svg>
  );
}

function PlayerButtonPreview(): JSX.Element {
  const lang = language();
  useColorScheme();
  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);

  const videoLabel = lang === "vi" ? "Video trên trang web" : "A video on the page";
  return (
    <main className="v67-stage" lang={lang}>
      <div className="v67-player-wrap">
        <div aria-label={videoLabel} className="v67-player" role="img">
          <PlayGlyph />
        </div>
        <div className="v67-overlay">
          <PlayerButton lang={lang} site="https://download.blender.org/peach/bigbuckbunny_movies/" />
        </div>
      </div>
    </main>
  );
}

/** The V67 player button overlay with sample data (see player-button-preview-chrome.ts), for check-views. */
const app = document.querySelector<HTMLDivElement>("#app");
if (app !== null) createRoot(app).render(<PlayerButtonPreview />);

import {
  PLAYER_DOWNLOAD_COMMAND,
  PLAYER_HIDE_COMMAND,
  PLAYER_OPEN_APP_COMMAND,
  PLAYER_STATE_QUERY,
  hiddenSitesAfterAdding,
} from "../media/player.ts";
import { DEFAULT_POLICY, hiddenButtonSite, type CapturePolicy } from "../capture/policy.ts";

/**
 * Sample `chrome` environment for V67 (`player-button.html`) matching the approved design data:
 * a video on download.blender.org with an online engine and `media.streams`.
 */
const SAMPLE_SITE = "https://download.blender.org/peach/bigbuckbunny_movies/";
const SAMPLE_VIDEO = {
  kind: "file" as const,
  url: "https://download.blender.org/peach/bigbuckbunny_movies/BigBuckBunny_320x180.mp4",
  title: "Big Buck Bunny",
  height: 1080,
  size: 64_657_027,
  protected: false,
};

let currentPolicy: CapturePolicy = {
  ...DEFAULT_POLICY,
  hidden_button_sites: [],
  revision: 3,
};

const playerSampleChrome = {
  runtime: {
    sendMessage: async (message: { type?: string; site?: string }) => {
      if (message?.type === PLAYER_STATE_QUERY) {
        return {
          online: true,
          hidden: hiddenButtonSite(currentPolicy, SAMPLE_SITE),
          policy: currentPolicy,
          hasStreams: true,
          media: [SAMPLE_VIDEO],
        };
      }
      if (message?.type === PLAYER_DOWNLOAD_COMMAND) {
        return { ok: true };
      }
      if (message?.type === PLAYER_HIDE_COMMAND) {
        currentPolicy = {
          ...currentPolicy,
          hidden_button_sites: hiddenSitesAfterAdding(currentPolicy, message.site || SAMPLE_SITE),
          revision: currentPolicy.revision + 1,
        };
        return { ok: true, policy: currentPolicy };
      }
      if (message?.type === PLAYER_OPEN_APP_COMMAND) {
        return { ok: true };
      }
      return { origin: "http://127.0.0.1:17480" };
    },
  },
  i18n: {
    getUILanguage: () => new URLSearchParams(window.location.search).get("lang") ?? navigator.language ?? "vi",
  },
};

if ((window as { chrome?: unknown }).chrome === undefined) {
  Object.defineProperty(window, "chrome", { configurable: true, value: playerSampleChrome });
}

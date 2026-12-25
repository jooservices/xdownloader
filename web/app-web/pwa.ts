import { useCallback, useEffect, useState } from "react";

type Offer = Event & { prompt(): Promise<void>; userChoice: Promise<{ outcome: "accepted" | "dismissed" }> };
export type Install = { kind: "none" | "prompt" | "guide"; install(): Promise<void> };

function isIos(): boolean {
  const standalone = (navigator as { standalone?: boolean }).standalone === true;
  return /iPad|iPhone|iPod/.test(navigator.userAgent) && !standalone;
}

/** What the app can offer to install it: the button of the browser, or on iOS the short guide. */
export function useInstall(): Install {
  const [offer, setOffer] = useState<Offer>();
  useEffect(() => {
    const onOffer = (e: Event) => {
      e.preventDefault();
      setOffer(e as Offer);
    };
    const onDone = () => setOffer(undefined);
    window.addEventListener("beforeinstallprompt", onOffer);
    window.addEventListener("appinstalled", onDone);
    return () => {
      window.removeEventListener("beforeinstallprompt", onOffer);
      window.removeEventListener("appinstalled", onDone);
    };
  }, []);
  const install = useCallback(async () => {
    if (offer === undefined) {
      return;
    }
    await offer.prompt();
    const { outcome } = await offer.userChoice;
    setOffer(outcome === "accepted" ? undefined : offer);
  }, [offer]);
  const kind = offer !== undefined ? "prompt" : isIos() ? "guide" : "none";
  return { kind, install };
}

/** Registers the worker that keeps the shell. A browser without workers, or a refusal, leaves the page as it is. */
export async function registerShell(): Promise<void> {
  if (!import.meta.env.PROD || !("serviceWorker" in navigator)) {
    return;
  }
  await navigator.serviceWorker.register("/sw.js").catch(() => undefined);
}

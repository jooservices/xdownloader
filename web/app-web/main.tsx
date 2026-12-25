import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { RouterProvider, createBrowserRouter } from "react-router";
import { Providers } from "./providers.tsx";
import { registerShell } from "./pwa.ts";
import { routes } from "./routes.tsx";

const root = document.getElementById("root");

if (import.meta.env.MODE === "sample") {
  const { installSampleData } = await import("./sample-mode.ts");
  installSampleData(globalThis);
}

void registerShell();

if (root !== null) {
  createRoot(root).render(
    <StrictMode>
      <Providers>
        <RouterProvider router={createBrowserRouter(routes)} />
      </Providers>
    </StrictMode>,
  );
}

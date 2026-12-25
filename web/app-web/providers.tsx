import type { ReactNode } from "react";
import { MantineProvider } from "@mantine/core";
import { theme, variables } from "@xdownloader/design";
import { Appearance } from "./appearance.tsx";
import "@mantine/core/styles.css";
import "@xdownloader/design/tokens.css";

export function Providers(p: { children?: ReactNode }) {
  return (
    <MantineProvider theme={theme} cssVariablesResolver={variables} defaultColorScheme="auto">
      <Appearance>{p.children}</Appearance>
    </MantineProvider>
  );
}

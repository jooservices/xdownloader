import type { ReactNode } from "react";
import { MantineProvider } from "@mantine/core";
import { theme, variables } from "@xdownloader/design";
import { LanguageProvider } from "@xdownloader/design/i18n";
import "@mantine/core/styles.css";
import "@xdownloader/design/tokens.css";

export function Providers(p: { children?: ReactNode }) {
  return (
    <MantineProvider theme={theme} cssVariablesResolver={variables} defaultColorScheme="auto">
      <LanguageProvider language="vi">{p.children}</LanguageProvider>
    </MantineProvider>
  );
}

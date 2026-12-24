import { ActionIcon, Tooltip, type ActionIconProps } from "@mantine/core";
import type { ComponentPropsWithRef, ReactNode } from "react";

type Props = ActionIconProps &
  Omit<ComponentPropsWithRef<"button">, keyof ActionIconProps> & {
    label: string;
    children: ReactNode;
    /** For long lists: the browser's own tooltip costs nothing to mount. */
    light?: boolean;
  };

/** An icon button always carries a name, for the tooltip and for a screen reader. */
export function IconAction({ label, children, light, ...rest }: Props) {
  const button = (
    <ActionIcon aria-label={label} title={light ? label : undefined} {...rest}>
      {children}
    </ActionIcon>
  );
  return light ? button : <Tooltip label={label}>{button}</Tooltip>;
}

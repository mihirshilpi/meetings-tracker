import type { HTMLAttributes, ReactNode } from "react";

export interface VisuallyHiddenProps extends HTMLAttributes<HTMLSpanElement> {
  children: ReactNode;
}

/** Read by VoiceOver, not drawn. Use with role="status" for recording announcements (UI-SPEC §9). */
export function VisuallyHidden({ children, className, ...rest }: VisuallyHiddenProps) {
  return (
    <span className={["mt-visually-hidden", className ?? ""].join(" ")} {...rest}>
      {children}
    </span>
  );
}

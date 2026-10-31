import type { ButtonHTMLAttributes, ElementType, HTMLAttributes, ReactNode } from "react";
import styles from "./Material.module.css";

export type MaterialKind = "sidebar" | "popover" | "hud" | "pill";

interface MaterialBaseProps {
  kind: MaterialKind;
  children?: ReactNode;
}

/** A material surface rendered as any non-button element (`div` by default; `nav`, `aside`, `section`…). */
export interface MaterialElementProps extends MaterialBaseProps, HTMLAttributes<HTMLElement> {
  as?: Exclude<ElementType, "button">;
}

/** A material surface that is itself a button (capsules): accepts `type`, `disabled`, `onClick`… */
export interface MaterialButtonProps extends MaterialBaseProps, ButtonHTMLAttributes<HTMLButtonElement> {
  as: "button";
}

export type MaterialProps = MaterialElementProps | MaterialButtonProps;

/**
 * Paints a macOS material: background + backdrop blur, falling back to opaque
 * colours (and a hairline border on hud/popover/pill) under Reduce Transparency.
 */
export function Material(props: MaterialProps) {
  const { kind, className, children } = props;
  const classes = [styles.material, styles[kind], className ?? ""].join(" ");
  if (props.as === "button") {
    const { kind: _k, as: _a, className: _c, children: _ch, type = "button", ...rest } = props;
    return (
      <button type={type} className={classes} {...rest}>
        {children}
      </button>
    );
  }
  const { kind: _k, as, className: _c, children: _ch, ...rest } = props;
  const Tag: ElementType = as ?? "div";
  return (
    <Tag className={classes} {...rest}>
      {children}
    </Tag>
  );
}

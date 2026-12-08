import type { CSSProperties } from "react";
import { isHex } from "../../theme/color";
import type { ThemeDef } from "../../theme/types";
import { resolveColors } from "./resolve";
import styles from "./ThemeThumb.module.css";

/**
 * A miniature of the app drawn in one theme's own colours. The colours are custom properties on
 * its own root, so nothing leaks to the rest of the window. Colours the theme leaves out are
 * derived by the same color-mix rules as styles/tokens.css (see .thumb), colours with no mix
 * rule (hot, cold, stage, text on accent) come from resolveColors.
 */
export function ThemeThumb({ def }: { def: ThemeDef }) {
  const c = def.colors;
  const full = resolveColors(def);
  const vars: Record<string, string> = {
    "--bg": full.background,
    "--text": full.text,
    "--accent": full.accent,
    "--on-accent": full.onAccent,
    "--hot": full.hot,
    "--cold": full.cold,
    "--stage": full.stage,
  };
  if (isHex(c.surface)) vars["--surface"] = c.surface;
  if (isHex(c.raised)) vars["--raised"] = c.raised;
  if (isHex(c.border)) vars["--line"] = c.border;
  if (isHex(c.muted)) vars["--muted"] = c.muted;
  const r = typeof def.radius === "number" && Number.isFinite(def.radius) ? Math.min(16, Math.max(0, def.radius)) : 8;
  vars["--radius"] = `${r}px`;

  return (
    <span className={styles.thumb} style={vars as CSSProperties} aria-hidden="true">
      <span className={styles.bar}>
        <i className={styles.title} />
        <i className={styles.chip} />
        <i className={styles.grow} />
        <i className={styles.cta} />
      </span>
      <span className={styles.body}>
        <span className={styles.stage}>
          <i className={styles.board} />
          <i className={styles.hot} />
          <i className={styles.cold} />
        </span>
        <span className={styles.panel}>
          <i className={styles.l1} />
          <i className={styles.l2} />
          <i className={styles.l3} />
          <i className={styles.button} />
        </span>
      </span>
    </span>
  );
}

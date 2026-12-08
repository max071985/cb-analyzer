import { DEFAULT_SEMANTIC } from "../../theme/builtin";
import { BLACK, isHex, mix, parseHex, readableOn, toHex } from "../../theme/color";
import type { ThemeDef } from "../../theme/types";

export type FullColors = { [K in keyof ThemeDef["colors"]]-?: string };

const pick = (v: string | null | undefined): string | null => (isHex(v) ? v : null);

/**
 * Every colour of a theme as hex, derived exactly as theme/apply.ts and styles/tokens.css do
 * (surface 4%, raised 10%, line 16%, muted 64% of the way from background to text).
 * Used for the contrast check and for "Save a copy"; the miniatures let CSS do the same work.
 */
export function resolveColors(def: ThemeDef): FullColors {
  const c = def.colors;
  const bgHex = pick(c.background) ?? "#131415";
  const textHex = pick(c.text) ?? "#eceeee";
  const accent = pick(c.accent) ?? textHex;
  const bg = parseHex(bgHex)!;
  const text = parseHex(textHex)!;
  const sem = DEFAULT_SEMANTIC[def.appearance === "light" ? "light" : "dark"];
  const derive = (t: number) => toHex(mix(bg, text, t));
  return {
    background: bgHex,
    text: textHex,
    accent,
    surface: pick(c.surface) ?? derive(0.04),
    raised: pick(c.raised) ?? derive(0.1),
    border: pick(c.border) ?? derive(0.16),
    muted: pick(c.muted) ?? derive(0.64),
    onAccent: pick(c.onAccent) ?? toHex(readableOn(parseHex(accent)!)),
    hot: pick(c.hot) ?? sem.hot,
    cold: pick(c.cold) ?? sem.cold,
    ok: pick(c.ok) ?? sem.ok,
    warn: pick(c.warn) ?? sem.warn,
    stage: pick(c.stage) ?? toHex(mix(bg, BLACK, def.appearance === "light" ? 0.06 : 0.4)),
  };
}

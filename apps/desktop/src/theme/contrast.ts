import { DEFAULT_SEMANTIC, builtinById } from "./builtin";
import { BLACK, WHITE, contrast, isHex, mix, parseHex, readableOn, toHex, type RGB } from "./color";
import type { ThemeDef } from "./types";

/** Every colour used for information is small text somewhere, so icons get no lower limit. */
export const MIN_CONTRAST = 4.5;

const SIGNALS = ["hot", "cold", "ok", "warn"] as const;

/** A theme's colours as applied. null: left out, so styles/tokens.css derives it. */
interface Palette {
  background: string;
  text: string;
  accent: string;
  onAccent: string;
  surface: string | null;
  raised: string | null;
  muted: string | null;
  hot: string;
  cold: string;
  ok: string;
  warn: string;
  stage: string;
}

const VARS: Record<keyof Palette, string> = {
  background: "--bg", text: "--text", accent: "--accent", onAccent: "--on-accent",
  surface: "--surface", raised: "--raised", muted: "--muted",
  hot: "--hot", cold: "--cold", ok: "--ok", warn: "--warn", stage: "--stage",
};

const rgb = (hex: string): RGB => parseHex(hex)!;
const blend = (a: string, b: string, t: number) => toHex(mix(rgb(a), rgb(b), t));
const passes = (fg: string, on: string[]) => on.every((b) => contrast(rgb(fg), rgb(b)) >= MIN_CONTRAST);

function declared(def: ThemeDef): Palette {
  const look = def.appearance === "light" ? "light" : "dark";
  const fallback = builtinById(look === "light" ? "bench" : "graphite")!.colors;
  const c = def.colors ?? ({} as ThemeDef["colors"]);
  const pick = (v: unknown): string | null => (isHex(v) ? v : null);
  const background = pick(c.background) ?? fallback.background;
  const accent = pick(c.accent) ?? fallback.accent;
  const sem = DEFAULT_SEMANTIC[look];
  return {
    background,
    text: pick(c.text) ?? fallback.text,
    accent,
    onAccent: pick(c.onAccent) ?? toHex(readableOn(rgb(accent))),
    surface: pick(c.surface),
    raised: pick(c.raised),
    muted: pick(c.muted),
    hot: pick(c.hot) ?? sem.hot,
    cold: pick(c.cold) ?? sem.cold,
    ok: pick(c.ok) ?? sem.ok,
    warn: pick(c.warn) ?? sem.warn,
    stage: pick(c.stage) ?? toHex(mix(rgb(background), BLACK, look === "light" ? 0.06 : 0.4)),
  };
}

// The same mixes as styles/tokens.css.
const surfaceOf = (p: Palette, text = p.text) => p.surface ?? blend(p.background, text, 0.04);
const raisedOf = (p: Palette, text = p.text) => p.raised ?? blend(p.background, text, 0.1);
const mutedOf = (p: Palette) => p.muted ?? blend(p.background, p.text, 0.64);
/** The tinted box behind a caution note in the result panel. */
const cautionOf = (p: Palette) => blend(p.background, p.warn, 0.08);

/** Panels, dialogs and inputs: where any information colour can appear. */
const panels = (p: Palette, text = p.text) => [p.background, surfaceOf(p, text), raisedOf(p, text)];

function allPass(p: Palette): boolean {
  const written = [...panels(p), p.stage, cautionOf(p)];
  return (
    passes(p.text, written) &&
    passes(mutedOf(p), written) &&
    SIGNALS.every((k) => passes(p[k], panels(p))) &&
    passes(p.onAccent, [p.accent])
  );
}

/** The smallest step from `from` towards any of `targets` that satisfies `ok`. */
function nearest(from: string, targets: string[], ok: (c: string) => boolean): string | null {
  for (let step = 1; step <= 100; step++) {
    for (const to of targets) {
      const c = blend(from, to, step / 100);
      if (ok(c)) return c;
    }
  }
  return null;
}

/** Makes every pair readable without touching the background, or returns null. */
function solve(theme: Palette): Palette | null {
  const p = { ...theme };
  const ink = toHex(readableOn(rgb(p.background)));
  const inks = [ink, ink === toHex(BLACK) ? toHex(WHITE) : toHex(BLACK)];

  if (!passes(p.onAccent, [p.accent])) {
    const on = toHex(readableOn(rgb(p.accent)));
    p.onAccent = nearest(p.onAccent, [on], (c) => passes(c, [p.accent])) ?? on;
  }

  // Changing one colour moves the ones derived from it, so go round again until it settles.
  for (let round = 0; round < 3; round++) {
    const under = (text: string) => [...panels(p, text), cautionOf(p)];
    if (!passes(p.text, under(p.text))) {
      const text = nearest(p.text, inks, (c) => passes(c, under(c)));
      if (text) p.text = text;
      else {
        // No text colour reads on all of these surfaces: bring them towards the background.
        p.text = ink;
        for (const key of ["surface", "raised"] as const) {
          const now = key === "surface" ? surfaceOf(p) : raisedOf(p);
          if (!passes(ink, [now])) p[key] = nearest(now, [p.background], (c) => passes(ink, [c]));
        }
      }
    }
    if (!passes(p.text, [p.stage])) {
      p.stage = nearest(p.stage, [p.background], (c) => passes(p.text, [c])) ?? p.background;
    }
    const written = [...panels(p), p.stage, cautionOf(p)];
    if (!passes(mutedOf(p), written)) {
      p.muted = nearest(mutedOf(p), inks, (c) => passes(c, written)) ?? p.text;
    }
    for (const key of SIGNALS) {
      if (!passes(p[key], panels(p))) p[key] = nearest(p[key], inks, (c) => passes(c, panels(p))) ?? p.text;
    }
    if (allPass(p)) return p;
  }
  return null;
}

/**
 * The custom properties to override so that everything the app writes in a theme's colours can
 * be read. Empty for a theme that already passes. The theme itself is never changed.
 */
export function contrastFixes(def: ThemeDef): Record<string, string> {
  const theme = declared(def);
  if (allPass(theme)) return {};

  let fixed = solve(theme);
  // A mid-tone background leaves no room for anything: move it away from the text colour.
  const away = toHex(readableOn(rgb(theme.background))) === toHex(BLACK) ? toHex(WHITE) : toHex(BLACK);
  for (let step = 1; !fixed && step <= 100; step++) {
    fixed = solve({ ...theme, background: blend(theme.background, away, step / 100) });
  }
  if (!fixed) return {};

  const out: Record<string, string> = {};
  for (const key of Object.keys(VARS) as (keyof Palette)[]) {
    const value = fixed[key];
    if (value !== null && value !== theme[key]) out[VARS[key]] = value;
  }
  return out;
}

import { BUILTIN_THEMES, DEFAULT_SEMANTIC, builtinById, systemTheme } from "./builtin";
import { BLACK, contrast, isHex, mix, parseHex, readableOn, toHex } from "./color";
import { contrastFixes } from "./contrast";
import type { ThemeDef } from "./types";

/** The only custom properties a theme may touch. */
export const THEME_VARS = [
  "--bg", "--surface", "--raised", "--line", "--text", "--muted", "--accent", "--on-accent",
  "--hot", "--cold", "--ok", "--warn", "--stage", "--radius",
] as const;
const ALLOWED = new Set<string>(THEME_VARS);

const CHOICE_KEY = "cb-theme-choice";
const CACHE_KEY = "cb-theme-cache";

function setVar(root: HTMLElement, name: (typeof THEME_VARS)[number], value: string) {
  if (ALLOWED.has(name)) root.style.setProperty(name, value);
}

/** Colour if it is a valid hex, else null. Every value goes through here before it reaches the DOM. */
function valid(v: unknown): string | null {
  return isHex(v) ? v : null;
}

export function applyTheme(def: ThemeDef, root: HTMLElement = document.documentElement): void {
  for (const name of THEME_VARS) root.style.removeProperty(name);

  const fallback = builtinById(def.appearance === "light" ? "bench" : "graphite")!;
  const c = def.colors ?? ({} as ThemeDef["colors"]);
  const bgHex = valid(c.background) ?? fallback.colors.background;
  const textHex = valid(c.text) ?? fallback.colors.text;
  const accentHex = valid(c.accent) ?? fallback.colors.accent;
  const bg = parseHex(bgHex)!;

  setVar(root, "--bg", bgHex);
  setVar(root, "--text", textHex);
  setVar(root, "--accent", accentHex);
  setVar(root, "--on-accent", valid(c.onAccent) ?? toHex(readableOn(parseHex(accentHex)!)));

  // Left out on purpose when missing: tokens.css derives them from --bg and --text.
  const surface = valid(c.surface);
  const raised = valid(c.raised);
  const border = valid(c.border);
  const muted = valid(c.muted);
  if (surface) setVar(root, "--surface", surface);
  if (raised) setVar(root, "--raised", raised);
  if (border) setVar(root, "--line", border);
  if (muted) setVar(root, "--muted", muted);

  const sem = DEFAULT_SEMANTIC[def.appearance === "light" ? "light" : "dark"];
  setVar(root, "--hot", valid(c.hot) ?? sem.hot);
  setVar(root, "--cold", valid(c.cold) ?? sem.cold);
  setVar(root, "--ok", valid(c.ok) ?? sem.ok);
  setVar(root, "--warn", valid(c.warn) ?? sem.warn);
  setVar(
    root,
    "--stage",
    valid(c.stage) ?? toHex(mix(bg, BLACK, def.appearance === "light" ? 0.06 : 0.4)),
  );

  const r = typeof def.radius === "number" && Number.isFinite(def.radius) ? def.radius : null;
  if (r !== null) setVar(root, "--radius", `${Math.min(16, Math.max(0, r))}px`);

  // Safety notes are written in these colours: a theme must not be able to hide them.
  for (const [name, value] of Object.entries(contrastFixes(def))) {
    setVar(root, name as (typeof THEME_VARS)[number], value);
  }

  root.dataset.appearance = def.appearance === "light" ? "light" : "dark";
  // An explicit, clearly visible border means controls get an outline too.
  const bc = border ? parseHex(border) : null;
  if (bc && contrast(bc, bg) >= 3) root.dataset.bordered = "";
  else delete root.dataset.bordered;
}

export function isThemeDef(x: unknown): x is ThemeDef {
  if (!x || typeof x !== "object") return false;
  const t = x as Partial<ThemeDef>;
  return (
    typeof t.id === "string" &&
    typeof t.name === "string" &&
    (t.appearance === "light" || t.appearance === "dark") &&
    !!t.colors &&
    typeof t.colors === "object"
  );
}

export function prefersDark(): boolean {
  try {
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  } catch {
    return true;
  }
}

export function readChoice(): string {
  try {
    return localStorage.getItem(CHOICE_KEY) || "system";
  } catch {
    return "system";
  }
}

export function writeChoice(choice: string): void {
  try {
    localStorage.setItem(CHOICE_KEY, choice);
  } catch {
    // storage unavailable
  }
}

export function readCachedTheme(): ThemeDef | null {
  try {
    const raw = localStorage.getItem(CACHE_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    return isThemeDef(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

export function writeCachedTheme(def: ThemeDef): void {
  try {
    localStorage.setItem(CACHE_KEY, JSON.stringify(def));
  } catch {
    // storage unavailable
  }
}

/**
 * Resolve a choice against known themes, else system. `installed` is null until the list has
 * loaded; only then may the cached copy stand in, or a theme deleted from disk would live forever.
 */
export function resolveTheme(choice: string, installed: ThemeDef[] | null, dark: boolean): ThemeDef {
  if (choice === "system") return systemTheme(dark);
  const found = BUILTIN_THEMES.find((t) => t.id === choice) ?? installed?.find((t) => t.id === choice);
  if (found) return found;
  const cached = installed === null ? readCachedTheme() : null;
  if (cached && cached.id === choice) return cached;
  return systemTheme(dark);
}

/** Call once before React renders so the first paint already has the right colours. */
export function applyStoredTheme(): void {
  try {
    applyTheme(resolveTheme(readChoice(), null, prefersDark()));
  } catch {
    applyTheme(systemTheme(true));
  }
}

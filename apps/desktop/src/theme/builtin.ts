import type { ThemeDef } from "./types";

type Semantic = Record<"hot" | "cold" | "ok" | "warn", string>;

/** Used when a theme leaves a semantic colour out. */
export const DEFAULT_SEMANTIC: Record<ThemeDef["appearance"], Semantic> = {
  light: { hot: "#c22d1b", cold: "#1560bd", ok: "#1c7443", warn: "#8a5800" },
  dark: { hot: "#ff6a52", cold: "#5fa8ff", ok: "#4cc38a", warn: "#e5b454" },
};

const base = { schema: 1, version: "1.0.0", author: "CB Analyzer" } as const;

export const BUILTIN_THEMES: ThemeDef[] = [
  {
    ...base,
    id: "bench",
    name: "Bench",
    appearance: "light",
    colors: {
      background: "#f3f4f4", surface: "#ffffff", text: "#16181a", muted: "#5a6165", accent: "#16181a",
      hot: "#c22d1b", cold: "#1560bd", ok: "#1c7443", warn: "#8a5800", stage: "#e4e6e6",
    },
  },
  {
    ...base,
    id: "graphite",
    name: "Graphite",
    appearance: "dark",
    colors: {
      background: "#131415", surface: "#1a1c1d", text: "#eceeee", muted: "#9aa1a4", accent: "#eceeee",
      hot: "#ff6a52", cold: "#5fa8ff", ok: "#4cc38a", warn: "#e5b454", stage: "#0c0d0d",
    },
  },
  {
    ...base,
    id: "soldermask",
    name: "Solder mask",
    appearance: "dark",
    colors: {
      background: "#0e2b22", surface: "#133528", text: "#e9f2ec", muted: "#9db8aa", accent: "#e3c27a",
      hot: "#ff7a5c", cold: "#7cb8ff", ok: "#7ad6a0", warn: "#f0c35a", stage: "#081c16",
    },
  },
  {
    ...base,
    id: "violet",
    name: "Violet",
    appearance: "dark",
    colors: {
      background: "#20132f", surface: "#291a3b", text: "#f1ebf8", muted: "#b3a3c6", accent: "#e3c27a",
      hot: "#ff7a5c", cold: "#7cb8ff", ok: "#7ad6a0", warn: "#f0c35a", stage: "#160c22",
    },
  },
  {
    ...base,
    id: "high-contrast",
    name: "High contrast",
    appearance: "dark",
    colors: {
      background: "#000000", surface: "#000000", text: "#ffffff", muted: "#d6d6d6", border: "#ffffff",
      accent: "#ffe500", hot: "#ff8a75", cold: "#7cc4ff", ok: "#6ee7a0", warn: "#ffd54a", stage: "#000000",
    },
  },
];

export const BUILTIN_IDS = BUILTIN_THEMES.map((t) => t.id);

export function builtinById(id: string): ThemeDef | undefined {
  return BUILTIN_THEMES.find((t) => t.id === id);
}

/** `system` resolves to one of these. */
export function systemTheme(prefersDark: boolean): ThemeDef {
  return builtinById(prefersDark ? "graphite" : "bench")!;
}

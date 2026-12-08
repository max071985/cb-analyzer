export const REQUIRED_COLORS = ["background", "text", "accent"] as const;
export const OPTIONAL_COLORS = ["surface", "raised", "border", "muted", "onAccent", "hot", "cold", "ok", "warn", "stage"] as const;

export interface ThemeDef {
  schema: 1;
  id: string;
  name: string;
  author?: string | null;
  version?: string | null;
  appearance: "light" | "dark";
  colors: Record<(typeof REQUIRED_COLORS)[number], string> &
    Partial<Record<(typeof OPTIONAL_COLORS)[number], string | null>>;
  radius?: number | null;
}

export interface ThemeList {
  themes: ThemeDef[];
  dir: string;
  skipped: { file: string; reason: string }[];
}

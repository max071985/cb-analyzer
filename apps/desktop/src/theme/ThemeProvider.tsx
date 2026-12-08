import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { applyTheme, prefersDark, readChoice, resolveTheme, writeCachedTheme, writeChoice } from "./apply";
import { BUILTIN_THEMES } from "./builtin";
import type { ThemeDef, ThemeList } from "./types";

export interface ThemeApi {
  builtin: ThemeDef[];
  installed: ThemeDef[];
  skipped: ThemeList["skipped"];
  dir: string;
  /** "system" or a theme id */
  choice: string;
  active: ThemeDef;
  setChoice(id: string): void;
  /** Installs, reloads the list and applies it. */
  install(path: string): Promise<ThemeDef>;
  /** Falls back to "system" if it was the active one. */
  remove(id: string): Promise<void>;
}

const ThemeContext = createContext<ThemeApi | null>(null);

const EMPTY: ThemeList = { themes: [], dir: "", skipped: [] };

async function fetchList(): Promise<ThemeList | null> {
  try {
    const list = await invoke<ThemeList>("list_themes");
    return {
      themes: Array.isArray(list?.themes) ? list.themes : [],
      dir: list?.dir ?? "",
      skipped: Array.isArray(list?.skipped) ? list.skipped : [],
    };
  } catch {
    return null; // plain browser or backend not ready: built-ins only
  }
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [loaded, setLoaded] = useState(false);
  const [choice, setChoiceState] = useState<string>(readChoice);
  const [list, setList] = useState<ThemeList>(EMPTY);
  const [dark, setDark] = useState<boolean>(prefersDark);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!mq) return;
    const on = () => setDark(mq.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, []);

  const reload = useCallback(async () => {
    const next = await fetchList();
    if (next && alive.current) {
      setList(next);
      setLoaded(true);
    }
    return next;
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const active = useMemo(
    () => resolveTheme(choice, loaded ? list.themes : null, dark),
    [choice, loaded, list.themes, dark],
  );

  // The chosen theme is gone from disk: say so in the settings too, not only in the colours.
  useEffect(() => {
    if (!loaded || choice === "system") return;
    if ([...BUILTIN_THEMES, ...list.themes].some((t) => t.id === choice)) return;
    setChoiceState("system");
    writeChoice("system");
  }, [loaded, list.themes, choice]);

  useEffect(() => {
    applyTheme(active);
    writeCachedTheme(active);
  }, [active]);

  // The window theme also drives prefers-color-scheme inside the webview, so "system" must
  // release it (null) or it would keep reporting the last forced theme instead of the OS one.
  const windowTheme = choice === "system" ? null : active.appearance;
  useEffect(() => {
    try {
      void getCurrentWindow()
        .setTheme(windowTheme)
        .catch(() => {});
    } catch {
      // not running inside Tauri
    }
  }, [windowTheme]);

  const setChoice = useCallback((id: string) => {
    setChoiceState(id);
    writeChoice(id);
  }, []);

  const install = useCallback(
    async (path: string) => {
      const def = await invoke<ThemeDef>("install_theme", { filePath: path });
      await reload();
      setList((l) => (l.themes.some((t) => t.id === def.id) ? l : { ...l, themes: [...l.themes, def] }));
      setChoice(def.id);
      return def;
    },
    [reload, setChoice],
  );

  const remove = useCallback(
    async (id: string) => {
      await invoke("remove_theme", { id });
      if (choice === id) setChoice("system");
      await reload();
    },
    [choice, reload, setChoice],
  );

  const value = useMemo<ThemeApi>(
    () => ({
      builtin: BUILTIN_THEMES,
      installed: list.themes,
      skipped: list.skipped,
      dir: list.dir,
      choice,
      active,
      setChoice,
      install,
      remove,
    }),
    [list, choice, active, setChoice, install, remove],
  );

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeApi {
  const v = useContext(ThemeContext);
  if (!v) throw new Error("useTheme outside ThemeProvider");
  return v;
}

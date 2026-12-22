import { describe, expect, it } from "vitest";
import { applyTheme } from "./apply";
import { BUILTIN_THEMES, builtinById } from "./builtin";
import { contrast, mix, parseHex, toHex } from "./color";
import { contrastFixes } from "./contrast";
import type { ThemeDef } from "./types";

const files = import.meta.glob("../../../../themes/*.cbtheme", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const BUNDLED = [...BUILTIN_THEMES, ...Object.values(files).map((raw) => JSON.parse(raw) as ThemeDef)];

function apply(def: ThemeDef) {
  const vars: Record<string, string> = {};
  const data: Record<string, string> = {};
  const root = {
    style: {
      setProperty: (k: string, v: string) => { vars[k] = v; },
      removeProperty: (k: string) => { delete vars[k]; },
    },
    dataset: data,
  };
  applyTheme(def, root as unknown as HTMLElement);
  return { vars, data };
}

/** Pairs below 4.5:1 among what the browser would draw, with tokens.css filling the gaps. */
function unreadable(def: ThemeDef): string[] {
  const { vars } = apply(def);
  const blend = (a: string, b: string, t: number) => toHex(mix(parseHex(a)!, parseHex(b)!, t));
  const bg = vars["--bg"];
  const text = vars["--text"];
  const panels = {
    bg,
    surface: vars["--surface"] ?? blend(bg, text, 0.04),
    raised: vars["--raised"] ?? blend(bg, text, 0.1),
  };
  const written = { ...panels, stage: vars["--stage"], caution: blend(bg, vars["--warn"], 0.08) };
  const pairs: [string, string, Record<string, string>][] = [
    ["text", text, written],
    ["muted", vars["--muted"] ?? blend(bg, text, 0.64), written],
    ...["hot", "cold", "ok", "warn"].map((k): [string, string, Record<string, string>] => [k, vars[`--${k}`], panels]),
    ["on-accent", vars["--on-accent"], { accent: vars["--accent"] }],
  ];
  return pairs.flatMap(([name, fg, on]) =>
    Object.entries(on)
      .filter(([, b]) => contrast(parseHex(fg)!, parseHex(b)!) < 4.5)
      .map(([where, b]) => `${name} ${fg} on ${where} ${b}`),
  );
}

const theme = (colors: Partial<ThemeDef["colors"]>, appearance: ThemeDef["appearance"] = "dark"): ThemeDef => ({
  schema: 1,
  id: "t",
  name: "T",
  appearance,
  colors: { background: "#101010", text: "#f0f0f0", accent: "#f0f0f0", ...colors },
});

/** Applied properties before readability was enforced. */
const BEFORE: Record<string, ReturnType<typeof apply>> = {
  "bench": {"vars":{"--bg":"#f3f4f4","--text":"#16181a","--accent":"#16181a","--on-accent":"#ffffff","--surface":"#ffffff","--muted":"#5a6165","--hot":"#c22d1b","--cold":"#1560bd","--ok":"#1c7443","--warn":"#8a5800","--stage":"#e4e6e6"},"data":{"appearance":"light"}},
  "graphite": {"vars":{"--bg":"#131415","--text":"#eceeee","--accent":"#eceeee","--on-accent":"#000000","--surface":"#1a1c1d","--muted":"#9aa1a4","--hot":"#ff6a52","--cold":"#5fa8ff","--ok":"#4cc38a","--warn":"#e5b454","--stage":"#0c0d0d"},"data":{"appearance":"dark"}},
  "soldermask": {"vars":{"--bg":"#0e2b22","--text":"#e9f2ec","--accent":"#e3c27a","--on-accent":"#000000","--surface":"#133528","--muted":"#9db8aa","--hot":"#ff7a5c","--cold":"#7cb8ff","--ok":"#7ad6a0","--warn":"#f0c35a","--stage":"#081c16"},"data":{"appearance":"dark"}},
  "violet": {"vars":{"--bg":"#20132f","--text":"#f1ebf8","--accent":"#e3c27a","--on-accent":"#000000","--surface":"#291a3b","--muted":"#b3a3c6","--hot":"#ff7a5c","--cold":"#7cb8ff","--ok":"#7ad6a0","--warn":"#f0c35a","--stage":"#160c22"},"data":{"appearance":"dark"}},
  "high-contrast": {"vars":{"--bg":"#000000","--text":"#ffffff","--accent":"#ffe500","--on-accent":"#000000","--surface":"#000000","--line":"#ffffff","--muted":"#d6d6d6","--hot":"#ff8a75","--cold":"#7cc4ff","--ok":"#6ee7a0","--warn":"#ffd54a","--stage":"#000000"},"data":{"appearance":"dark","bordered":""}},
  "blueprint": {"vars":{"--bg":"#0a2540","--text":"#e8f1fb","--accent":"#f2f7ff","--on-accent":"#0a2540","--surface":"#0f3050","--raised":"#19406a","--line":"#2d5a89","--muted":"#a2bddb","--hot":"#ff8f6b","--cold":"#62d6ff","--ok":"#6fe0a8","--warn":"#ffd166","--stage":"#061a2e","--radius":"4px"},"data":{"appearance":"dark"}},
  "kapton": {"vars":{"--bg":"#1a1206","--text":"#f6ead2","--accent":"#e8a33d","--on-accent":"#1a1206","--surface":"#241a0b","--raised":"#33260f","--line":"#4a3716","--muted":"#bba988","--hot":"#ff5d6c","--cold":"#6cb8ff","--ok":"#86d98f","--warn":"#f6dc7a","--stage":"#0e0903","--radius":"8px"},"data":{"appearance":"dark"}},
  "silkscreen": {"vars":{"--bg":"#f3efe3","--text":"#15140f","--accent":"#1f1e17","--on-accent":"#fbf9f2","--surface":"#fbf9f2","--raised":"#e7e1d0","--line":"#cdc5ae","--muted":"#5b5647","--hot":"#b3261e","--cold":"#14589b","--ok":"#2d6a35","--warn":"#85550a","--stage":"#e3dcc8","--radius":"2px"},"data":{"appearance":"light"}},
};

/** The only bundled colours that were below 4.5:1 (all on the raised fill). */
const DARKENED: Record<string, Record<string, string>> = {
  bench: { "--hot": "#ba2b1a", "--ok": "#1b6f40", "--warn": "#895700" },
  soldermask: { "--hot": "#ff7d5f" },
};

describe("bundled themes", () => {
  it("are all covered", () => {
    expect(BUNDLED.map((t) => t.id).sort()).toEqual(Object.keys(BEFORE).sort());
  });

  it.each(BUNDLED.map((t) => [t.id, t] as const))("%s looks as before", (id, def) => {
    const was = BEFORE[id];
    expect(apply(def)).toEqual({ data: was.data, vars: { ...was.vars, ...DARKENED[id] } });
  });

  it.each(BUNDLED.map((t) => [t.id, t] as const))("%s is readable and not marked low contrast", (_id, def) => {
    expect(unreadable(def)).toEqual([]);
    expect(contrastFixes(def)).toEqual({});
  });

  it("darkens the old Bench colours to the built-in ones at run time", () => {
    const bench = builtinById("bench")!;
    const old = { ...bench, colors: { ...bench.colors, hot: "#c22d1b", ok: "#1c7443", warn: "#8a5800" } };
    expect(contrastFixes(old)).toEqual(DARKENED.bench);
  });
});

describe("unreadable themes", () => {
  it.each([
    ["text the colour of the background", theme({ text: "#101010" })],
    ["light theme, text the colour of the background", theme({ background: "#fafafa", text: "#fafafa" }, "light")],
    ["invisible warning", theme({ warn: "#101010" })],
    ["invisible hot and cold", theme({ hot: "#151515", cold: "#101010" })],
    ["invisible muted text", theme({ muted: "#111111" })],
    ["invisible ok", theme({ ok: "#101010" })],
    ["colour that only fails on raised", theme({ raised: "#808080", warn: "#e5b454" })],
    ["white panels on a black window", theme({ surface: "#ffffff", raised: "#ffffff" })],
    ["panels nothing can be read on together", theme({ background: "#777777", surface: "#ffffff", raised: "#000000" })],
    ["mid-grey everything", theme({ background: "#777777", text: "#777777", muted: "#777777", hot: "#777777", warn: "#777777" })],
    ["stage the colour of the text", theme({ stage: "#f0f0f0" })],
    ["button label the colour of the button", theme({ onAccent: "#f0f0f0" })],
  ])("%s becomes readable", (_name, def) => {
    const declared = JSON.stringify(def);
    expect(unreadable(def)).toEqual([]);
    expect(Object.keys(contrastFixes(def)).length).toBeGreaterThan(0);
    expect(JSON.stringify(def)).toBe(declared); // the theme itself is not rewritten
  });

  it("leaves the colours that pass alone", () => {
    const { vars } = apply(theme({ warn: "#101010", hot: "#ff6a52" }));
    expect(vars["--hot"]).toBe("#ff6a52");
    expect(vars["--text"]).toBe("#f0f0f0");
    expect(vars["--bg"]).toBe("#101010");
    expect(vars["--surface"]).toBeUndefined();
  });

  it("never leaves an unreadable pair, whatever the colours", () => {
    let seed = 7;
    const rand = () => (seed = (seed * 48271) % 2147483647);
    const colour = () => `#${(rand() % 0x1000000).toString(16).padStart(6, "0")}`;
    const bad: string[] = [];
    for (let i = 0; i < 600; i++) {
      const c: Partial<ThemeDef["colors"]> = { background: colour(), text: colour(), accent: colour() };
      for (const k of ["surface", "raised", "muted", "onAccent", "hot", "cold", "ok", "warn", "stage"] as const) {
        if (rand() % 2) c[k] = colour();
      }
      const found = unreadable(theme(c, i % 2 ? "light" : "dark"));
      if (found.length) bad.push(`${JSON.stringify(c)}: ${found.join("; ")}`);
    }
    expect(bad.slice(0, 5)).toEqual([]);
  });
});

# UI redesign: spec and contracts

The shared contract for everyone working on the `ui-redesign` branch. If the code and this
file disagree, ask the orchestrator; don't guess.

## 1. Who it is for and what it must feel like

A repair technician at a bench, one hand on a FLIR C5, glancing at the screen. English or
Russian. Offline Windows PC, window from 1080x720 up. They want one answer: **where is this
board wrong?**

**The one idea: the only strong colour on screen is heat.** The chrome is neutral and quiet.
Hot and cold are the loudest things in the window. (The old UI used `#38bdf8` for its accent
*and* for "cold". Never again: the accent never means temperature.)

Rules that follow from it:

- One screen. The image is the hero and fills the space; everything else is a thin frame.
- At most ONE primary button visible at a time: the next step.
- Controls appear when they become useful, and are absent (not disabled) before that.
- Structure by spacing and type, not boxes. No card-in-card, no border around everything, no
  drop shadows except on things that float (popover, dialog, toast, probe).
- No gradients (except the temperature legend, which is data), no glow, no glass, no emoji,
  no uppercase-tracked eyebrow labels, no decorative icons, no left colour bars on rows.
- Sentence case. Plain words for the bench: "reference", not "golden"; "board", not
  "profile"; "capture", not "UUT R-JPEG". Buttons say what happens. Errors say what to do.
- Motion 120-200 ms, only to show a change of state. Honour `prefers-reduced-motion`.
- Every control: keyboard reachable, visible `:focus-visible`, accessible name.
- Shortcuts compare `event.code` (`KeyO`, `Digit1`), NEVER `event.key`: a Russian layout
  sends Cyrillic letters. Ignore shortcuts while typing or while a dialog is open.

## 2. Workflow

```
+------------------------------------------------------------------+
| Default PCB Rev A v   [Front|Back]        (chips)    Aim   Gear  |  48px top bar
+---------------------------------------------+--------------------+
|                                             | 4 suspects         |
|                                             |                    |
|              STAGE (4:3, fills)             | 1  Hot    +25.9 C  |
|         markers, cursor temperature         | 2  Cold   -10.8 C  |
|                                             | ...                |
|                                             |                    |
|  [Heat|Difference|Thermal|Reference|Compare]| [Next capture]     |
+---------------------------------------------+--------------------+
                                                 340px panel
```

Chips in the top bar exist only while active: "Watching <folder>" (click = stop), warm-up
countdown (click = cancel).

The stage is a state machine for the current (board, side):

| State | Stage shows | Primary action |
|---|---|---|
| no boards | "Add your first board" | New board (secondary: Import) |
| no reference for this side | "Add a reference capture of a good board (front)" | Choose capture -> becomes the reference |
| ready | "Drop a capture here" | Choose capture. Quiet secondary row: Watch a folder, Warm up 60 s, Handheld/Stand |
| busy | previous image dimmed, or empty, with "Comparing with reference..." | none |
| error | what failed, in words | Choose another capture |
| result | the viewer | (in panel) Next capture |

The panel exists only in the result state; otherwise the stage has full width.

**Drop anything anywhere** (Tauri drag-drop event gives real paths): `.jpg/.jpeg` inspects (or
becomes the reference when the side has none); `.cbprofile` imports the board; `.cbtheme`
installs and applies the theme.

### Verdict (this is a diagnostic tool: it must never reassure wrongly)

Panel headline, first match wins:
1. `alignment.passed === false`: "Alignment is weak" + guidance + button "Align by hand". The
   findings still list below but are described as unreliable. NEVER say healthy here.
2. anomalies > 0: "4 suspects" (correct Russian plural forms: use `Intl.PluralRules`).
3. otherwise: "No suspects found". Not "healthy" or "good": absence of heat difference only.

`stats.global_shift_warning` non-null adds a quiet notice under the headline in all cases.

### Results are per (board, side)

Keyed by `profileId + side`. Switching side or board shows *that* result, never a stale one
from another board. File a payload under `payload.report.side`, not under the currently
selected side, and drop it if the board was switched meanwhile (file it under its own key).
Uploading a new reference, or deleting a board, discards its results.

## 3. Features that must survive

Board list/select/create/edit/delete (delete now asks to confirm) - reference upload
front/back - ROI, exclusion masks, functional zones (draw, rename, delete) - mode, soak time,
hot/cold thresholds - `.cbprofile` import/export - open capture - watch folder - soak timer -
5 image layers - per-pixel temperature readout (capture, reference, raw delta, envelope delta,
zone) - alignment quality details - manual 4-point alignment - anomaly list with hints and
zones - through-board correlation - recent inspections (read-only list) - HTML report export -
live camera alignment coach (camera choice, ghost outline, sound, ROI, quad) - EN/RU.

Known bugs in the old code; the redesign must not carry them over:
- `useEffect` with no dependency array around `listen(...)` and the live loop (re-subscribes
  every render; unlisten race under StrictMode because `listen` resolves after cleanup).
- Results of one board shown under another after switching.
- Editor canvas does not repaint when the reference image loads.
- Delete without confirmation. Rejected promises that nobody catches.
- Camera keeps running after leaving the live view.
- `Number(x) || default` makes 0 and "-" impossible to type in number fields.

## 4. Files and ownership

All frontend paths under `apps/desktop/src/`. Edit only files you own. CSS: CSS Modules
(`X.module.css`) next to the component.

| Area | Files |
|---|---|
| foundation | `styles/*.css`, `ui/*`, `theme/*`, `main.tsx`, `vite-env.d.ts`, `useStrings.ts`, stubs of every view below |
| backend | `src-tauri/**`, `crates/**`, `api.ts`, `types.ts` |
| inspect | `App.tsx`, `App.module.css`, `state/*`, `views/inspect/*` |
| boards | `views/boards/*` |
| live + settings | `views/live/*`, `views/settings/*`, `/themes/*`, `docs/themes.md` |

`i18n.tsx` keeps only locale state and the `format*` helpers (orchestrator owns). Each area
keeps its own copy in `<area>/strings.ts`:

```ts
export const strings = defineStrings({ en: { open: "Choose capture" }, ru: { open: "Выбрать снимок" } });
// component: const s = useStrings(strings);   // TS enforces ru has exactly en's keys
```

View contracts (named exports):

```ts
views/boards/BoardPicker   { boards: ProfileRecord[]; current: ProfileRecord | null; onSelect(id: string): void;
                             onNew(): void; onEdit(id: string): void; onImport(): void; onExport(id: string): void }
views/boards/BoardEditor   { record: ProfileRecord | null /* null = new */; initialSide: BoardSide; onClose(): void;
                             onSaved(rec: ProfileRecord): void; onReferenceChanged(id: string, side: BoardSide): void;
                             onDeleted(id: string): void }
views/live/LiveView        { record: ProfileRecord; side: BoardSide; mode: AlignmentMode; onModeChange(m): void; onExit(): void }
views/settings/SettingsDialog { onClose(): void }   // rendered only while open
```

## 5. Design tokens (CSS custom properties on `:root`)

Colour (set by themes): `--bg` window, `--surface` panel/popover, `--raised` hover/selected/
inputs, `--line` hairline, `--text`, `--muted` secondary text, `--accent` + `--on-accent`
primary button, selection and focus, `--hot`, `--cold`, `--ok`, `--warn`, `--stage` behind
images. No hex literal or named colour outside `styles/tokens.css` and `theme/builtin.ts`,
except the fixed white-on-black of things drawn over photos, which use `--photo-ink` (#fff)
and `--photo-shade` (rgb(0 0 0 / .65)).

Shape: `--radius` (theme may override, default 8px), `--radius-sm` = calc(var(--radius) * .6).
Space: `--s1` 4 `--s2` 8 `--s3` 12 `--s4` 16 `--s5` 24 `--s6` 32 `--s7` 48.
Type: one family, bundled, "IBM Plex Sans Variable" (has Cyrillic); `--fs-xs` 12 `--fs-sm` 13
`--fs-md` 14 (body) `--fs-lg` 17 `--fs-xl` 24 `--fs-2xl` 36. Weights 400/500/600 only.
Temperatures always `font-variant-numeric: tabular-nums`, with a real minus sign (U+2212).
Motion: `--dur` 160ms, `--ease` cubic-bezier(.2,0,0,1).

## 6. Themes

A theme is one JSON file, extension `.cbtheme`:

```json
{
  "schema": 1,
  "id": "kapton",
  "name": "Kapton",
  "author": "optional",
  "version": "1.0.0",
  "appearance": "dark",
  "colors": { "background": "#1a1206", "text": "#f6ead2", "accent": "#e8a33d" },
  "radius": 8
}
```

- Required: `schema` (=1), `id`, `name`, `appearance` (`light`|`dark`), `colors.background`,
  `colors.text`, `colors.accent`.
- Optional colours: `surface raised border muted onAccent hot cold ok warn stage`. Missing ones
  are derived (mix of background and text; semantic ones from per-appearance defaults;
  `onAccent` = black or white, whichever contrasts more).
- Colours are `#rgb` or `#rrggbb` only. No CSS functions, no `url()`. That makes a theme from a
  stranger harmless: it is data, never CSS.
- `id`: `^[a-z0-9][a-z0-9-]{0,39}$`. Reserved: `system` and built-in ids. `name` 1-40 chars,
  `author` <= 60, `version` <= 20, `radius` 0-16. File <= 64 KB. Unknown keys are ignored.
- Installed themes live in `<app local data>/themes/<id>.cbtheme`. Same id again = update.
  A broken file there must be skipped and reported, never crash the app.

Built-ins: `bench` (light), `graphite` (dark), `soldermask` (dark green, ENIG gold accent),
`violet` (purple board, gold accent), `high-contrast`.
Choice `system` (default) = bench or graphite following the OS.

```
bench         bg #f3f4f4 surface #ffffff text #16181a muted #5a6165 accent #16181a hot #c22d1b cold #1560bd ok #1c7443 warn #8a5800 stage #e4e6e6
graphite      bg #131415 surface #1a1c1d text #eceeee muted #9aa1a4 accent #eceeee hot #ff6a52 cold #5fa8ff ok #4cc38a warn #e5b454 stage #0c0d0d
soldermask    bg #0e2b22 surface #133528 text #e9f2ec muted #9db8aa accent #e3c27a hot #ff7a5c cold #7cb8ff ok #7ad6a0 warn #f0c35a stage #081c16
violet        bg #20132f surface #291a3b text #f1ebf8 muted #b3a3c6 accent #e3c27a hot #ff7a5c cold #7cb8ff ok #7ad6a0 warn #f0c35a stage #160c22
high-contrast bg #000000 surface #000000 text #ffffff muted #d6d6d6 border #ffffff accent #ffe500 hot #ff8a75 cold #7cc4ff ok #6ee7a0 warn #ffd54a stage #000000
```

The thermal images come from Rust with a fixed scientific palette. That is measurement, not
decoration: themes never change it.

TypeScript contract (`theme/types.ts`, shared with `api.ts`):

```ts
export const REQUIRED_COLORS = ["background", "text", "accent"] as const;
export const OPTIONAL_COLORS = ["surface","raised","border","muted","onAccent","hot","cold","ok","warn","stage"] as const;
export interface ThemeDef {
  schema: 1; id: string; name: string; author?: string | null; version?: string | null;
  appearance: "light" | "dark";
  colors: Record<(typeof REQUIRED_COLORS)[number], string> & Partial<Record<(typeof OPTIONAL_COLORS)[number], string | null>>;
  radius?: number | null;
}
export interface ThemeList { themes: ThemeDef[]; dir: string; skipped: { file: string; reason: string }[] }
```

`theme/ThemeProvider.tsx` exports `ThemeProvider` and

```ts
useTheme(): {
  builtin: ThemeDef[]; installed: ThemeDef[]; skipped: ThemeList["skipped"]; dir: string;
  choice: string;                 // "system" or a theme id
  active: ThemeDef;
  setChoice(id: string): void;
  install(path: string): Promise<ThemeDef>;   // installs, reloads list, applies it
  remove(id: string): Promise<void>;          // falls back to "system" if it was active
}
```

Choice and the last applied theme are cached in localStorage and applied before first paint
(no flash). Also calls `getCurrentWindow().setTheme(appearance)` so the title bar matches.

## 7. Backend commands (Tauri)

New: `list_themes() -> ThemeList`, `install_theme(filePath) -> ThemeDef`, `remove_theme(id)`,
`export_theme(theme, outPath) -> string`.

Changed: the inspection cache is keyed by (profile id, side) and keeps the decoded capture, so
`run_manual_alignment(profileId, side, uutPtsNorm, goldPtsNorm)` and
`export_html_report(profileId, side, outDir)` act on the result the user is looking at, not on
whichever ran last. `InspectionPayload.overlay_rgb_url` is replaced by `blend_url`: the heat
blend WITHOUT baked-in boxes/labels/ROI (the UI draws interactive markers). The exported HTML
report keeps its annotated overlay. Heavy commands run off the main thread so the window never
freezes. The folder watcher emits `flir-file-detected` once per finished file.

`api.ts` additions: `listThemes installTheme removeTheme exportTheme pickThemeFile pickSaveTheme`.

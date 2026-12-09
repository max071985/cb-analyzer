# CB Analyzer — User Manual & Bench Tutorial

> [!TIP]
> **Prefer a formatted offline reader?** Open [user-manual.html](user-manual.html) in any browser for a two-column layout with dark/light mode and click-to-zoom screenshots.  
> *Russian version:* [Руководство пользователя (Markdown)](user-manual.ru.md) · [Interactive HTML](user-manual.ru.html)

**CB Analyzer** is an offline-first Windows diagnostic workbench for electrical engineers and repair technicians. It compares radiometric thermal captures of a powered printed circuit board (PCB) against a known-good **reference** board ("Golden" baseline) to pinpoint hot faults (shorts, overloaded ICs, current-limiting parts) and cold faults (unpowered rails, open fuses, disabled regulators).

## Contents
- [1. Design Philosophy & What Changed](#1-design-philosophy--what-changed)
- [2. How CB Analyzer Works (Core Mechanics)](#2-how-cb-analyzer-works-core-mechanics)
- [3. Workspace Overview & Quick Start](#3-workspace-overview--quick-start)
- [4. Setting Up Boards, References & Zones](#4-setting-up-boards-references--zones)
- [5. Step-by-Step Inspection Tutorial](#5-step-by-step-inspection-tutorial)
- [6. Manual 4-Point Alignment (`Align by hand`)](#6-manual-4-point-alignment-align-by-hand)
- [7. Live Camera Aiming Coach (`Aim`)](#7-live-camera-aiming-coach-aim)
- [8. Settings, Language & Custom Themes](#8-settings-language--custom-themes)
- [9. Keyboard Shortcuts](#9-keyboard-shortcuts)
- [10. Command-Line Tool (`cb-cli`) & Troubleshooting](#10-command-line-tool-cb-cli--troubleshooting)

---

## 1. Design Philosophy & What Changed

The redesigned interface is built around one bench rule: **the only strong colour on screen is heat.**

- **Single-screen workspace:** The board image fills the stage; the top bar and right-hand findings panel stay neutral and quiet so hot (red/orange) and cold (blue) anomalies stand out immediately.
- **One primary action at a time:** Controls appear only when relevant to the current state.
- **Plain bench terminology:** *Board* (profile), *Reference* (known-good capture), *Capture* (board under test), *Stand* / *Handheld* (shooting mode).
- **100% offline & local:** All board profiles, reference captures, inspection history, and custom themes live locally on your PC. No internet connection or paid camera SDK is required.
- **Bilingual EN / RU:** Switch between English and Russian at any time in **Settings**; keyboard shortcuts work regardless of whether your keyboard is currently in English or Russian layout.

---

## 2. How CB Analyzer Works (Core Mechanics)

Understanding what happens under the hood helps you shoot better captures and interpret findings accurately.

```mermaid
flowchart LR
    A["FLIR C5 R-JPEG\n(APP1 FLIR\\0 FFF)"] --> B["Extract 160x120 °C\n+ Clean 640x480 RGB"]
    B --> C["2-Stage Alignment\nRootSIFT + ±3 px Polish"]
    C --> D["3x3 Spatial Envelope\n& Ambient median_delta"]
    D --> E["Hot / Cold Findings\n& Front/Back Link"]
```

### 2.1 Why Radiometric FFF Extraction Is Mandatory
When a **Teledyne FLIR C5** saves an image (`FLIRxxxx.jpg`), the visible JPEG preview shown on the camera screen is auto-ranged, lossy, and cluttered with UI overlays (colorbar, crosshairs, logos). Auto-ranging can hide serious faults:
- A hot IC at `55.6 °C` can be clipped or washed out if the camera colorbar caps lower.
- A cold/unpowered rail (`~25.6 °C` vs. a `38.2 °C` reference) can look brightly coloured on-camera because auto-ranging stretches a narrow temperature span across the entire palette.

CB Analyzer ignores the camera's rendered preview and reads the embedded **APP1 `FLIR\0` FFF** container directly from the R-JPEG:
1. **Raw 16-bit thermal frame (`160×120`):** Lossless pixel counts converted to true **°C** using the camera's embedded Planck calibration constants (`R1, R2, B, F, O`), emissivity, and reflected/atmospheric temperature.
2. **Clean visible RGB (`640×480`):** The HUD-free photo from the FLIR C5's visible camera, used for feature matching and overlays.
3. **Thermal-to-visual mapping (`PiPInfo`):** Scale (`Real2IR`) and `(OffsetX, OffsetY)` aligning the `160×120` thermal grid with the `640×480` RGB image.

### 2.2 Two-Stage Alignment (`Handheld` vs. `Stand`)
Because handheld shots vary in X/Y position, rotation, and distance (which changes close-range parallax between the FLIR C5's offset IR and RGB lenses), CB Analyzer aligns every capture to the reference in two stages:
1. **Stage 1 — RGB Feature Homography:** Extracts RootSIFT features on the clean RGB images and computes a RANSAC homography (`H_rgb`), then projects it into thermal coordinates via `PiPInfo`.
   - **Handheld** mode allows wider movement (`scale` `0.85–1.18×`, `center_shift <= 120 px`, `mean_reproj_err <= 2.5 px`).
   - **Stand** (`Fixed`) mode enforces tighter jig/stand tolerances (`scale` `0.94–1.06×`, `center_shift <= 45 px`, `mean_reproj_err <= 2.0 px`, `inliers >= 12`) and warns if the board has shifted.
2. **Stage 2 — Thermal Parallax Polish:** Performs a fast `±3 px` truncated-L1 translation search over the board ROI to cancel residual close-range lens parallax without being pulled by localized hotspots.

### 2.3 Steep-Gradient `3×3` Spatial Envelope & Anomaly Detection
On a real PCB, temperatures can drop by `~14 °C` over a single thermal pixel next to a hot IC. Naive pixel-by-pixel subtraction (`capture − reference`) turns even a `1 px` alignment residual into a false `20 °C` dipole spike.

To prevent false positives, CB Analyzer uses a **morphological min/max spatial envelope** (`spatial_tolerance_px = 1`, i.e., a `3×3` neighborhood around each pixel):
1. For each valid pixel `(x, y)` inside the **Board area** (and outside any **Ignore** masks), it computes `[g_min, g_max]` from the reference's `3×3` neighborhood.
2. It computes the **ambient/soak shift** (`median_delta = median(capture − reference)` across the board). If the whole board is noticeably warmer or cooler than the reference, a quiet **global shift notice** appears under the verdict.
3. Each pixel is tested against `[g_min, g_max]` both **as-is** (absolute envelope) and **ambient-normalized** (`capture − median_delta` vs. `[g_min, g_max]`).
4. Pixels exceeding the **Hot** thresholds (default `+4.5 °C` relative / `+5.0 °C` absolute, or `>= 80.0 °C` absolute alarm) or **Cold** thresholds (default `−4.5 °C` relative / `−5.0 °C` absolute) are grouped into 8-connected components; tiny noise speckles smaller than `min_blob_pixels` (`4 px`) are filtered out.

### 2.4 Through-Board Front/Back Correlation
If you inspect both the **Front** and **Back** sides of the same board in a session, CB Analyzer mirrors the back side's normalized X coordinate (`1.0 − x`) onto the front side. When a hotspot or cold zone aligns through the PCB, the finding displays a clickable link (`Also on the back: no. 1` / `Also on the front: no. 1`) to jump straight to the matching side.

---

## 3. Workspace Overview & Quick Start

When you open CB Analyzer with a board that already has a reference capture, you land on the **Ready** screen:

![Ready state](screenshots/en/01-ready.png)
*Figure 1 — The clean Ready screen: top bar (board picker, Front/Back toggle, Aim, Settings) and centered drop/capture stage.*

- **Top Bar (48 px):**
  - **Board selector** (left): Shows the active board name and revision; click to switch, create, edit, import, or export boards.
  - **Front | Back** toggle: Switch which side of the board you are inspecting.
  - **Status chips** (appear only when active): *Watching `<folder>`* (click to stop) and *Warm-up `m:ss`* (click to cancel).
  - **Aim** button: Opens the live USB-C camera alignment coach (available when the selected side has a reference).
  - **Settings** gear icon (right): Opens themes and language settings (`Ctrl+,`).
- **Stage (center):** Shows the current workflow state (*Add your first board* → *Add a reference capture* → *Drop a capture here* → *Result viewer*).
- **Drag and drop anywhere in the window:**
  - Drop a **`.jpg` / `.jpeg`** FLIR R-JPEG to inspect it (or to set it as the reference if the current side has none yet — drop a single file for a reference).
  - Drop a **`.cbprofile`** file to import a shared board profile.
  - Drop a **`.cbtheme`** file to install and immediately apply a theme.

> [!NOTE]
> **First launch:** If the database is empty and the repository's `raw-data/` folder is present, CB Analyzer preloads **Default PCB (FLIR C5) Rev A** with front (`FLIR0024.jpg`) and back (`FLIR0026.jpg`) references so you can test inspections right away.

---

## 4. Setting Up Boards, References & Zones

### 4.1 Choosing, Importing & Exporting Boards
Click the board name in the top-left corner to open the **Board Picker**:

![Board picker popover](screenshots/en/02-board-picker.png)
*Figure 2 — Board picker showing reference status, edit button, New board, Import, and Export actions.*

- Each row shows the board's name, revision, and reference status (*Front and back*, *Front only*, *Back only*, or *No reference*).
- When you have 7 or more boards, a search box appears automatically at the top of the popover.
- Click the **pencil icon** on any row to edit that board, or use **New board**, **Import board…**, and **Export `<name>`…** at the bottom.
- **`.cbprofile` bundles** package the board's settings, reference captures, ROI, and zones into a single portable file for air-gapped sharing between benches.

### 4.2 Creating & Replacing Your Own Reference (Golden Standard)

You can create a **Reference** (formerly called a "golden standard") from any radiometric capture of a known-good board. Because every future inspection is measured against it, taking a clean reference saves time on every repair.

#### Bench Shooting Checklist (Before Opening the File)
1. **Use a verified working board** powered at the exact same supply voltage, current limit, and load state you will use during repair inspections.
2. **Let it thermally stabilize:** Power the board on for the full warm-up/soak duration (for example, `60 s` or longer for boards with large heatsinks) so components reach steady state—then enter that same duration in **Detection → Warm-up**.
3. **Frame straight-on at a repeatable distance:** Hold the FLIR C5 perpendicular to the PCB (or mount it on an overhead stand) with the **entire board** inside the frame and a slight margin around all four edges. Consistent distance keeps close-range IR/RGB parallax matched.
4. **Control reflections & background:** Place the board on a matte ESD mat and avoid bright overhead glare behind shiny connectors or metal shields.
5. **Shoot both sides (optional):** Save **Front** and **Back** `FLIRxxxx.jpg` files directly on the FLIR C5 if you want two-sided inspection and through-board correlation.

#### Adding or Replacing a Reference in CB Analyzer
- **Method A — Creating a new board:** Open the **Board Picker** (top-left) → **New board** → enter **Name** and **Revision** → under **Reference**, pick **Front** (or **Back**) → click **Choose capture** and select your known-good `FLIRxxxx.jpg`. Switch to the other side and repeat if needed.
- **Method B — Empty side on the main screen:** Select a board and side that has no reference yet; the stage prompts *"Add a reference capture of a good board (front/back)"*. Click **Choose reference** (<kbd>O</kbd>) or drag and drop a **single** `.jpg` anywhere onto the window (multi-file drop is blocked here so the app never guesses which photo is the good board).
- **Method C — Replacing an existing reference:** Open the **Board Picker** → click the **pencil (Edit)** icon → under **Reference**, select **Front** or **Back** → click **Replace** and choose the updated `FLIRxxxx.jpg`. (Any cached inspection result for that side is cleared automatically.)

> [!TIP]
> **Right after uploading your reference:** Draw a tight **Board area** ROI excluding the desk, cables, and clamps; cover shiny metal shields or brackets with **Ignore** masks; add optional **Component** zones; set **Warm-up** & thresholds; and click **Save**. Use **Export `<name>`…** in the Board Picker to share the finished `.cbprofile` bundle with other benches.

### 4.3 Editing a Board, Reference & Zones
The **Board Editor** lets you configure everything about a PCB model:

![Board editor](screenshots/en/03-board-editor.png)
*Figure 3 — Board Editor: drawing Board area, Component zones (U1 Power IC), Ignore masks (Metal bracket), and Detection thresholds.*

1. **Name & Revision:** Enter the board name (required to save) and optional revision (e.g., `Rev A`).
2. **Reference (Front / Back):** Switch between **Front** and **Back** on the right. If a side has no reference yet, click **Choose capture** and pick a FLIR R-JPEG of a known-good board. Once loaded, the editor displays the reference temperature range and camera model, with a **Replace** button if you need to update it.
3. **Drawing Tools (above the clean RGB image):**
   - **Select:** Click any shape to select it. Drag to move, drag a corner handle to resize, use arrow keys (`Shift+Arrow` for larger steps) to nudge, or press `Delete` to remove a component/ignore zone.
   - **Board area (green):** Drag around the PCB interior. Only pixels inside this region are inspected on **both sides**—use it to exclude the ESD mat, cables, or shiny frame edges.
   - **Component (amber):** Drag around a key IC, regulator, or subsystem and rename it in the right-hand list (e.g., `U1 Power IC`). Any anomaly overlapping this box is labelled with its name.
   - **Ignore (dashed red):** Drag over shiny metal shields, bare connectors, or components that are normally hot/reflective on that side. Findings inside an ignored area are skipped.
4. **Detection (expandable section on the right):**
   - **Default shooting mode:** `Handheld` or `On a stand`.
   - **Warm-up:** Soak time in seconds (e.g., `60 s`) used by the bench warm-up timer.
   - **Hot threshold:** Relative temperature rise above the reference (default `4.5 °C`). Lower values catch subtler heating.
   - **Cold threshold:** Entered **as a negative number** (default `−4.5 °C`). Values closer to zero catch smaller under-heating differences.
5. Click **Save** (or **Delete board**, which asks for confirmation and does not touch your original JPEG files on disk).

---

## 5. Step-by-Step Inspection Tutorial

### Step 1: Prepare & Capture
1. Select your board and side (**Front** or **Back**).
2. *(Optional)* Click **Warm up 60 s** on the Ready screen (or inside the **More** menu during results) to start the soak countdown chip in the top bar while the board powers on and stabilizes.
3. Choose **Handheld** or **Stand** mode.
4. Shoot a radiometric photo with your FLIR C5, then either:
   - Click **Choose capture** (`O`) and pick the `.jpg`,
   - Drag and drop one or more `.jpg` files anywhere onto the window, or
   - Click **Watch a folder** to monitor a directory (for example, your FLIR C5 USB Mass Storage DCIM folder or a transfer folder). Every new finished JPEG is automatically queued and inspected.

### Step 2: Read the Verdict & Hot Faults
When inspection finishes, the stage displays the board and the right-hand panel summarizes the verdict:

![Hot fault inspection](screenshots/en/04-inspect-hot.png)
*Figure 4 — Hot fault in U1 Power IC (+25.2 °C beyond envelope, 53.9 °C peak), zoomed 3.0× with floating cursor readout and back-side link.*

- **Headline:** Shows the count of suspects (e.g., `6 suspects`), `No suspects found`, or `Alignment is weak`.
- **Global shift notice:** If the entire board is warmer or cooler than the reference (here `3.6 °C cooler`), a note reminds you to check ambient temperature and warm-up time.
- **Findings list:** Click any row (or press `↑` / `↓`, or click a numbered box on the image) to select it. The stage smoothly zooms in on the finding (showing the `3.0×` reset chip in the top-left) and expands the row with:
  - **Capture** peak temperature (`53.9 °C`), **Reference** peak (`31.2 °C`), and **Area** (`64 px`).
  - Matched **Component zone** (`U1 Power IC`).
  - **Triage hints** (e.g., checking resistance-to-ground on adjacent rails for shorted MLCCs before replacing the hot IC).
  - **Through-board link** (`Also on the back: no. 1`) if the opposite side was also inspected and has a matching anomaly.
- **Floating cursor readout:** Hover anywhere over the image to see a live readout chip under the pointer: Capture °C, Reference °C, raw Difference, Beyond envelope ΔT, and the matched Zone name.

### Step 3: Switch Layers & Check Alignment Quality
Use the floating pill bar at the bottom of the stage (or keys `1`–`5`) to switch between the 5 inspection layers:

| Key | Layer | What it shows |
|---|---|---|
| `1` | **Heat** | Anomaly heat overlay blended onto the clean visible RGB photo. |
| `2` | **Difference** | Signed temperature difference map (`−20 °C` blue to `+20 °C` yellow/red) with a scale bar. |
| `3` | **Thermal** | Full radiometric Ironbow thermal image of the capture (`t_min` to `t_max °C`). |
| `4` | **Reference** | Full radiometric Ironbow thermal image of the reference board. |
| `5` | **Compare** | Interactive split-screen wipe between **Reference** (left) and **Capture** (right). |

![Difference layer and alignment details](screenshots/en/05-inspect-difference.png)
*Figure 5 — Difference layer (−20 to +20 °C diverging scale) with expanded Alignment metrics (83% confidence, 49 of 53 matches, 1.18 px error).*

- **Zoom & Pan:** Scroll the mouse wheel to zoom toward the cursor (up to `8×`), drag to pan, double-click or click the top-left `3.0×` chip to reset to `1×`.
- **Alignment disclosure:** Expand **Alignment** in the right panel to inspect confidence (`83%`), inlier matches (`49 of 53`), reprojection error (`1.18 px`), scale (`1.122×`), rotation (`0.6°`), and shift (`10.0 px`).
- **Recent disclosure:** Expand **Recent** to review the last inspections for this board.

![Compare split-view layer](screenshots/en/06-inspect-compare.png)
*Figure 6 — Interactive Compare split-view wiping between Reference (left) and Capture (right) thermal frames.*

- In **Compare** (`5`) mode, drag the vertical divider handle (or focus it and use `←` / `→`, `Shift+Arrow` for `10%` steps, `Home` / `End`) to wipe between the Reference and Capture thermal frames.

### Step 4: Cold Faults & Clear Boards
CB Analyzer detects under-powered or open circuits just as clearly as shorts:

![Cold fault inspection](screenshots/en/07-inspect-cold.png)
*Figure 7 — Cold/unpowered rail (−12.0 °C, 25.6 °C vs. 38.2 °C) with global cooler-board shift notice and rail-check hints.*

- **Cold findings** appear in blue with a negative ΔT (e.g., `−12.0 °C`, Capture `25.6 °C` vs. Reference `38.2 °C`) and tailored triage hints (checking input/output rail voltages, fuses, `EN` pins, and MOSFET gates).
- When a board matches the reference within thresholds, the verdict reads **No suspects found** (*"No heat difference beyond the thresholds. That is all this check can say."*):

![No suspects found](screenshots/en/08-inspect-clear.png)
*Figure 8 — Known-good board verdict: “No suspects found — No heat difference beyond the thresholds. That is all this check can say.”*

- **Exporting a report:** Open the **More (`…`)** menu next to **Next capture** (or press `Ctrl+E`) and choose **Export report** to save a self-contained offline HTML + PNG comparison report (`report.html`, `report.json`, `delta_map.png`, `golden_thermal.png`, `uut_thermal.png`, `overlay_rgb.png`).

---

## 6. Manual 4-Point Alignment (`Align by hand`)

If a board is heavily damaged, charred, or shot at an extreme angle and automatic feature matching fails—or if the panel warns **Alignment is weak**—you can align the capture manually:

1. Click **Align by hand** (either directly under the *Alignment is weak* warning or in the **More (`…`)** menu).
2. Side-by-side **Capture** and **Reference** RGB panes open:

![Manual 4-point alignment](screenshots/en/09-manual-align.png)
*Figure 9 — Side-by-side 4-corner placement. Drag points or nudge with arrow keys; <kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes the last point.*

3. Click the **same four corners** of the board on both pictures (the prompt at the top guides you corner by corner, alternating between Capture and Reference).
4. Drag any placed point to fine-tune it, or select a point and nudge it with the arrow keys (`Shift+Arrow` for bigger steps). Press `Ctrl+Z` or click **Undo** to step back.
5. Click **Apply** to re-warp and re-analyze the capture using your 4-point homography.

---

## 7. Live Camera Aiming Coach (`Aim`)

When your FLIR C5 is connected over USB-C and exposed as a UVC webcam, click **Aim** in the top bar to line up the camera with the reference before pressing the shutter:

![Live camera aiming view](screenshots/en/10-live-aim.png)
*Figure 10 — Aim view showing the reference edge wireframe, Board area box, Hold/Stand toggle, outline slider, and sound lock cue.*

- **Reference outline:** Draws the reference board's edge wireframe over the live video feed. Adjust its visibility with the **Reference outline** slider.
- **ROI & Live Quad:** Shows the **Board area** rectangle and, once the board is recognized, a live quadrilateral around the detected board (amber while adjusting, green when locked).
- **One big instruction:** The panel gives a single readable-from-a-metre cue (*Move closer*, *Move back*, *Shift left/right/up/down*, *Rotate X°*, *Hold steady*, or **Locked. Press the shutter.**) plus a **Match %** progress bar.
- **Sound:** Toggle **Sound** on for subtle audio pitch cues as match confidence rises and a lock tone when aligned.
- **Troubleshooting:** If Windows blocks the camera, another app is using it, or the cable is unplugged, the panel explains what to check and provides **Start camera** / **Camera** selector controls. Click **Back to inspection** (or **Aim** again) to exit; the camera stops automatically.

---

## 8. Settings, Language & Custom Themes

Click the **Settings** gear icon (or press `Ctrl+,`) to configure appearance and language:

![Settings and themes dialog](screenshots/en/11-settings-themes.png)
*Figure 11 — Settings dialog with built-in themes, installed custom Kapton theme, Save a copy, and EN/RU language switcher.*

- **Language:** Switch immediately between **English** and **Русский**.
- **Built-in Themes:**
  - **System** (default): Follows Windows light/dark mode (`Bench` or `Graphite`).
  - **Bench** (light), **Graphite** (dark), **Solder mask** (dark PCB green with gold accent), **Violet** (dark purple with gold accent), and **High contrast** (pure black/white with yellow focus).
- **Installing `.cbtheme` files:** Click **Install theme…** or drop any `.cbtheme` file anywhere in the window. Example themes (`kapton.cbtheme`, `blueprint.cbtheme`, `silkscreen.cbtheme`) are included in the repository's `themes/` folder. Click the trash icon on an installed theme card to remove it.
- **Making your own theme:** Pick a theme close to what you want, click **Save a copy…**, edit the hex colors (`#rrggbb`) in the exported JSON file, keep the filename matching `"id"`, and install it. Settings automatically warns if text-to-background contrast falls below `4.5:1`.
- **Measurement integrity:** Themes style the window chrome only. Thermal and difference images always use fixed scientific palettes (`Ironbow` and diverging blue/red) so colors remain consistent across benches.

![Dark Solder mask theme showcase](screenshots/en/12-theme-soldermask.png)
*Figure 12 — Solder mask dark PCB theme with ENIG gold primary action button and vivid heat findings.*

---

## 9. Keyboard Shortcuts

Shortcuts match physical key positions (`event.code`), so they work identically in both English and Russian keyboard layouts. They are ignored while typing in text fields or when a dialog/menu is open.

| Context | Shortcut | Action |
|---|---|---|
| **Global** | <kbd>Ctrl</kbd> + <kbd>,</kbd> | Open Settings |
| **Inspection** | <kbd>O</kbd> | Choose capture (or reference if none) |
| **Inspection** | <kbd>F</kbd> | Flip board side (Front / Back) |
| **Inspection (Result)** | <kbd>1</kbd> – <kbd>5</kbd> | Switch layer (`Heat`, `Difference`, `Thermal`, `Reference`, `Compare`) |
| **Inspection (Result)** | <kbd>↑</kbd> / <kbd>↓</kbd> | Select previous / next finding |
| **Inspection (Result)** | <kbd>Esc</kbd> | Clear selected finding and reset zoom |
| **Inspection (Result)** | <kbd>Ctrl</kbd> + <kbd>E</kbd> | Export HTML report |
| **Compare divider** | <kbd>←</kbd> / <kbd>→</kbd> (<kbd>Shift</kbd> = 10%) | Move split divider (<kbd>Home</kbd> / <kbd>End</kbd> for extremes) |
| **Manual Alignment** | <kbd>Ctrl</kbd> + <kbd>Z</kbd> | Undo last corner point |
| **Manual Alignment** | Arrow keys (<kbd>Shift</kbd> = larger) | Nudge focused corner point |
| **Board Editor stage** | Arrow keys (<kbd>Shift</kbd> = larger) | Nudge selected zone |
| **Board Editor stage** | <kbd>Delete</kbd> / <kbd>Backspace</kbd> | Delete selected Component or Ignore zone |

---

## 10. Command-Line Tool (`cb-cli`) & Troubleshooting

### Using `cb-cli` for Batch & Headless Work
The workspace also includes `cb-cli` (`crates/cb-cli`) for scripting and verification:
- **Inspect a single R-JPEG** (print Planck calibration, PiP info, and min/median/p95/max °C, optionally extracting clean RGB + thermal PNGs):
  ```powershell
  cb-cli inspect raw-data\FLIR0028.jpg --extract-dir out\f28
  ```
- **Compare two captures** and generate an offline HTML/PNG report:
  ```powershell
  cb-cli compare --golden raw-data\FLIR0024.jpg --uut raw-data\FLIR0028.jpg --side front --mode handheld --out reports\check
  ```
- **Run the built-in 7-case evaluation suite** on `raw-data/`:
  ```powershell
  cb-cli demo-suite --raw-dir raw-data --out reports\demo
  ```

### Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| **"Could not compare this capture"** | File is a plain screenshot/photo without FLIR `APP1 FLIR\0` radiometric metadata. | Use original `FLIRxxxx.jpg` R-JPEG files directly from the FLIR C5. |
| **"Alignment is weak"** | Extreme angle, blurry shot, heavy board damage, or Stand mode used for a handheld shot. | Click **Align by hand** to place 4 corners, switch to **Handheld** mode, or retake with the full board in frame. |
| **Global shift warning (`warmer` / `cooler`)** | Ambient room temperature changed or board was not soaked long enough. | Use the **Warm up** timer to match the reference soak duration. |
| **False hotspots on shiny metal** | Specular reflection from shields, connectors, or mounting rails. | Open **Edit board** and cover shiny metal with an **Ignore** mask (or tighten **Board area**). |
| **Camera not found in Aim view** | FLIR C5 unplugged, asleep, or held by another app. | Connect via USB-C, wake the camera, close other camera/video apps, and click **Start camera**. |

# CB Analyzer — User Manual & Bench Tutorial

> [!TIP]
> **Prefer a formatted offline reader?** Open [user-manual.html](user-manual.html) in any browser for a two-column layout with dark/light mode and click-to-zoom screenshots.  
> *Russian version:* [Руководство пользователя (Markdown)](user-manual.ru.md) · [Interactive HTML](user-manual.ru.html)

> [!NOTE]
> **New in 0.3.0:** a **Home** button at the top left returns to the capture screen from anywhere ([section 3](#3-workspace-overview--quick-start)), and a **poor-match warning** stops a capture of the wrong side or the wrong board from being compared silently ([section 8.3](#poor-match-warning)).

**CB Analyzer** is an offline-first Windows diagnostic workbench for electrical engineers and repair technicians. It compares radiometric thermal captures of a powered printed circuit board (PCB) against a known-good **reference** board ("Golden" baseline) to pinpoint hot faults (shorts, overloaded ICs, current-limiting parts) and cold faults (unpowered rails, open fuses, disabled regulators).

## Contents
- [1. Design Philosophy & What Changed](#1-design-philosophy--what-changed)
- [2. How CB Analyzer Works (Core Mechanics)](#2-how-cb-analyzer-works-core-mechanics)
- [3. Workspace Overview & Quick Start](#3-workspace-overview--quick-start)
- [4. Setting Up Boards, References & Zones](#4-setting-up-boards-references--zones)
- [5. Step-by-Step Inspection Tutorial](#5-step-by-step-inspection-tutorial)
- [6. Manual 4-Point Alignment (`Align by hand`)](#6-manual-4-point-alignment-align-by-hand)
- [7. Live Camera Aiming Coach (`Aim`)](#7-live-camera-aiming-coach-aim)
- [8. Capture Methods & Setup Guides](#8-capture-methods--setup-guides)
- [9. Settings, Language & Custom Themes](#9-settings-language--custom-themes)
- [10. Keyboard Shortcuts](#10-keyboard-shortcuts)
- [11. Command-Line Tool (`cb-cli`) & Troubleshooting](#11-command-line-tool-cb-cli--troubleshooting)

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
   - **Poor-match check:** before anything is compared, CB Analyzer measures how far the homography would bend the capture out of shape. A capture of the same board side is close to a plain move, turn and zoom (at most about `1.8×` of uneven stretch on the sample captures). A capture of the other side or another board matches only a handful of points and would be stretched, folded or mirrored. When fewer than `10` points match, or the stretch exceeds `2.5×`, the app shows a **poor-match warning** instead of a distorted result (see [section 8.3](#poor-match-warning)).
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
*Figure 1 — The clean Ready screen: top bar (Home, board picker, Front/Back toggle, Aim, Settings) and centered drop/capture stage.*

- **Top Bar (48 px):**
  - **Home** (house icon, far left): Returns to the capture screen for the current board and side from anywhere: a result, an error screen, or **Aim**. The result on screen is cleared; past inspections stay under **Recent**. The button is greyed out when you are already there.
  - **Board selector**: Shows the active board name and revision; click to switch, create, edit, import, or export boards.
  - **Front | Back** toggle: Switch which side of the board you are inspecting.
  - **Status chips** (appear only when active): *Watching `<folder>`* (click to stop) and *Warm-up `m:ss`* (click to cancel).
  - **Aim** button: Opens the live USB-C camera alignment coach (available when the selected side has a reference).
  - **Settings** gear icon (right): Opens themes and language settings (`Ctrl+,`).
- **Stage (center):** Shows the current workflow state (*Add your first board* → *Add a reference capture* → *Drop a capture here* → *Result viewer*).
- **Drag and drop anywhere in the window:**
  - Drop a **`.jpg` / `.jpeg`** FLIR R-JPEG (or a **`.fff`**, including one saved by **Calibrated video**) to inspect it (or to set it as the reference if the current side has none yet — drop a single file for a reference).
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
2. **Reference (Front / Back):** Switch between **Front** and **Back** on the right. If a side has no reference yet, click **Choose capture** and pick a FLIR R-JPEG of a known-good board, or click **Calibrated video** to capture it from the camera's live USB video (see [section 8.6](#86-calibrated-video)). Once loaded, the editor displays the reference temperature range and camera model, with a **Replace** button if you need to update it.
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
4. Shoot a radiometric photo with your FLIR C5, then either (step-by-step guides for every method are in [section 8](#8-capture-methods--setup-guides)):
   - Click **Choose capture** (`O`) and pick the `.jpg`,
   - Drag and drop one or more `.jpg` files anywhere onto the window, or
   - Click **Watch a folder** to monitor the folder your captures are saved into (for example, the import folder of your FLIR software). Every new finished `.jpg` / `.fff` is automatically queued and inspected (see [section 8.4](#84-watch-a-folder)).
   - Click **Camera snapshot** to import the camera's own `.jpg` over USB, automatically on every shutter press if you like (see [section 8.5](#85-camera-snapshot-usb-import)).
   - Or skip the shutter entirely: click **Calibrated video** to capture straight from the camera's live USB video (see [section 8.6](#86-calibrated-video)).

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
*Figure 10 — Aim view: reference edge outline, Board area box, Handheld/Stand toggle, outline slider, sound cue, USB storage status, and the Capture calibrated (.fff) panel.*

- **Reference outline:** Draws the reference board's edge wireframe over the live video feed. Adjust its visibility with the **Reference outline** slider.
- **ROI & Live Quad:** Shows the **Board area** rectangle and, once the board is recognized, a live quadrilateral around the detected board (amber while adjusting, green when locked).
- **One big instruction:** The panel gives a single readable-from-a-metre cue (*Move closer*, *Move back*, *Shift left/right/up/down*, *Rotate X°*, *Hold steady*, or **Locked. Press the shutter.**) plus a **Match %** progress bar.
- **Sound:** Toggle **Sound** on for subtle audio pitch cues as match confidence rises and a lock tone when aligned.
- **Capture without the shutter:** **Capture calibrated (.fff)** takes a calibrated video capture from the same feed and inspects it straight away. It uses the scale fields in the Aim panel, is blocked while the picture is in colour, says under the scale fields when the scale clips, and always aligns in **Stand** mode (see [section 8.6](#86-calibrated-video)).
- **Troubleshooting:** If Windows blocks the camera, another app is using it, or the cable is unplugged, the panel explains what to check and provides **Start camera** / **Camera** selector controls. Click **Back to inspection**, **Aim** again, or **Home** to exit; the camera stops automatically.

---

## 8. Capture Methods & Setup Guides

CB Analyzer can take a capture in four ways. Each method below has its own guide, in the same layout: what it is for, what to set up before you start, the camera settings to check, the steps, and what the app tells you when something is off.

### 8.1 Which Method to Use

| Method | Best for | What CB Analyzer receives | Camera mode |
|---|---|---|---|
| **Choose capture** / drag and drop | Files you already have on the PC | The camera's original R-JPEG: 16-bit thermal frame **and** the clean visible photo | Handheld or Stand |
| **Watch a folder** | Files that land in a folder by themselves (FLIR software import folder, network share) | Same as above, one inspection per new file | Handheld or Stand |
| **Camera snapshot** (USB import) | Taking the camera's own `.jpg` straight off the FLIR C5 over USB, optionally on every shutter press | Same as above | Handheld or Stand |
| **Calibrated video** | Capturing from the PC without touching the camera, with the camera on a stand | A `160×120` radiometric `.fff` made from 10 averaged grayscale video frames, with **no** visible photo | Always **Stand** |

**Aim** (section 7) is not a capture method of its own: it helps you line up a handheld camera before you press the shutter. Its **Capture calibrated (.fff)** button takes a calibrated video capture with the scale fields in the Aim panel. It runs the colour, scale and clipping checks from 8.6 and shows the first problem under the scale fields, but not the camera or reference checks; for those, use the **Calibrated video** dialog.

### 8.2 Checks for Every Method

Before any capture, check these in CB Analyzer:

1. **Board and side.** The board picker shows the right board, and **Front / Back** matches the side you are shooting. A mismatch is the usual cause of the **poor-match warning** (8.3).
2. **Reference.** The side has a reference. If it has none, the first capture you add *becomes* the reference, so make it a known-good board.
3. **Camera mode.** **Handheld** when you hold the camera, **Stand** when it is fixed above the board. Calibrated video always uses Stand.
4. **Warm-up.** Power the board for the same time as the reference (use **Warm up**).
5. **Framing.** The whole board in the frame, from about the same distance and angle as the reference.
6. **Same method as the reference.** A calibrated video capture and a camera file measure temperature differently. Compare like with like; the result panel warns you if you do not (8.7).

### 8.3 Choose a File or Drag and Drop

**For:** files you already have: copied from the camera, received from a colleague, or saved by **Camera snapshot** or **Calibrated video**.

**Before you start:** have the original `FLIRxxxx.jpg` (or a `.fff`), copied without changes. Opening and saving it in a photo editor, or sending it through a chat or e-mail app that shrinks pictures, removes the temperatures.

**Camera settings:** none. Palette, measurement spots and on-screen layout do not matter, because CB Analyzer reads the raw thermal data inside the file, not the picture.

**Steps:**
1. Do the checks in 8.2.
2. Click **Choose capture** (or press `O`) and pick the `.jpg` / `.fff`, **or** drag one or more files anywhere onto the window. To set a reference, drop a single file.
3. The capture is queued and compared, or saved as the reference.

**When something is off:** the stage shows what went wrong, a numbered list of what to check, and the original error in small print underneath.

![Error screen for a file without temperature data](screenshots/en/13-error-guide.png)
*Figure 11 — A plain JPEG without temperature data: the stage names the problem, lists what to check, and shows the original error in small print.*

| Screen title | Usual cause | What the screen tells you to do |
|---|---|---|
| **This FLIR file has lost its temperature data** | A FLIR `.jpg` that was re-saved, compressed or exported as a picture | Copy the original from the camera again (Camera snapshot → Import, or File Explorer); do not edit or send it through chat apps; export the radiometric `.jpg` from FLIR software |
| **This picture was not taken by a FLIR thermal camera** | A photo from a phone or another camera | Use a FLIR `.jpg` / `.fff`, or capture with Calibrated video |
| **This picture has no temperature data** | A screenshot, a photo of a screen, or a **Save preview PNG** snapshot | Use the camera's original `.jpg`, or Calibrated video |
| **This is not a thermal capture file** | A different file type, or a file renamed to `.jpg` | Pick a `.jpg` / `.fff` saved by the camera |
| **The capture file is incomplete or damaged** | The file was still being copied, or the copy broke | Wait and retry, copy it again, check the cable, card or disk |
| **This file is too large to be one capture** | A video, sequence or archive | Pick one `FLIRxxxx.jpg` |
| **The file could not be read** | Moved, renamed, deleted, or held open by another program | Close the other program and choose the file again |
| **The capture could not be lined up with the reference** | Board not fully in frame, different board or side, blurry shot | Reframe and retake, use **Aim**; on a stand, click **Retry in Stand mode** |

The same title and steps appear in the board editor's **Reference** section when a reference cannot be added.

**Retry in Stand mode** appears only when the failed attempt used Handheld mode. It runs the same file again with the stand alignment, which also accepts a capture that is merely shifted a little. Use it only when the camera really was fixed above the board.

#### Poor-Match Warning

When a capture barely resembles the reference, CB Analyzer does not compare it straight away. A warning opens over the screen you were on, before the capture arrived:

![Poor-match warning over the Ready screen](screenshots/en/19-poor-match.png)
*Figure 12 — A back-side capture dropped while Front is selected: the warning lists what to check and what proceeding means, with the measured match in small print.*

| Check | Why |
|---|---|
| The **Front / Back** switch matches the side you photographed | Each side has its own reference; the other side never lines up |
| The **board profile** at the top left is the board you photographed | Another board's reference cannot match |
| Otherwise, retake with the whole board in the frame, from about the reference's distance and angle | A partial or steeply angled shot matches too few points; **Aim** helps line it up |

- **Cancel** (or <kbd>Esc</kbd>) drops the capture and returns to the screen from before it: the previous result, the Ready screen, or **Aim** if the capture came from there.
- **I understand, proceed** compares the same file anyway. The result opens with the headline **Alignment is weak** and offers **Align by hand** (section 6). Treat its findings with care: a stretched comparison can show hot or cold spots that are not real.

The warning applies to **Handheld** captures. In **Stand** mode, and for every calibrated video capture, a capture that cannot be matched falls back to the stand alignment (identity plus a small thermal shift) instead. Some captures of the wrong side match so few points that alignment fails outright; those show the error screen *The capture could not be lined up with the reference* instead of the warning.

### 8.4 Watch a Folder

**For:** files that arrive in a folder without you: an import folder your FLIR software copies into, a synced or network folder, or a folder you copy SD-card files into. Every new finished `.jpg` / `.jpeg` / `.fff` saved there is inspected automatically.

> [!NOTE]
> Connected over USB, the FLIR C5 normally appears in File Explorer as a **device** rather than a drive letter, and a device cannot be watched. For a direct USB connection use **Camera snapshot** (8.5) instead.

**Before you start:**
- Know the exact folder the files are written to. Only that folder is watched, **not its subfolders**.
- The side you will inspect has a reference. Without one, new files are skipped.

**Steps:**
1. Do the checks in 8.2.
2. Click **Watch a folder** (Ready screen or **More** menu) and pick the folder.
3. Read the message that appears (table below). A **Watching ‹folder›** chip appears in the top bar.
4. Save or copy new captures into the folder. Each one is inspected when the file has finished writing.
5. Click the **Watching** chip to stop.

Files that were already in the folder are left alone; only files saved after you start watching are inspected. To inspect older files, drop them on the window.

**When something is off:**

| Message | Meaning | What to do |
|---|---|---|
| *This folder has no captures of its own, but its subfolder ‹name› has N.* | You picked the parent folder; the camera software writes into a subfolder. The app looks up to two levels down, so picking a card's root finds `DCIM\100_FLIR` | Click **Watch ‹name›** on the message, or pick the subfolder |
| *This folder has N images (PNG, BMP…) but no .jpg or .fff captures.* | The folder receives screenshots or exported pictures | Make the software save or copy the original radiometric files here |
| *Watching, but the ‹side› has no reference yet…* | New files would be skipped | Add a reference for this side first |
| *New capture ignored: this board has no ‹side› reference yet.* | A file arrived while the side had no reference | Add the reference, then drop that file on the window |
| An error screen after a file arrives | The file itself is not usable | Follow the steps on the screen (see 8.3) |

![Watch-folder message for captures in a subfolder](screenshots/en/14-watch-wrong-level.png)
*Figure 13 — Watching a memory card's root folder: the captures are in `DCIM\100_FLIR`, so the message offers to watch that folder instead.*

### 8.5 Camera Snapshot (USB Import)

**For:** bringing the camera's own radiometric `.jpg` straight into CB Analyzer over USB, without copying files by hand. With **Auto-import on shutter**, every press of the camera's shutter is imported and inspected.

**Before you start:**
- A USB-C **data** cable (some cables only charge), plugged straight into the PC rather than an unpowered hub.
- The camera switched on and awake.
- FLIR software, the Windows Photos importer and other programs that might grab the camera closed.

**Camera settings:** none for the measurement. Palette and measurement spots do not change the radiometric data in the saved `.jpg`.

**Steps:**
1. Do the checks in 8.2.
2. Connect the camera and click **Camera snapshot** (Ready screen, *Add a reference* screen, **More** menu, or **Camera** in the board editor).
3. Wait for the **Radiometric FLIR storage (USB)** box to say *‹camera› connected*.
4. Either:
   - leave **Auto-import on shutter** on and press the shutter on the camera: the new `.jpg` is imported and inspected (or saved as the reference), **or**
   - pick a file in **Captures on camera** and click **Import latest (.jpg)** / **Import selected (.jpg)**.
5. Optional: **Take snapshot** fires the shutter from the PC (shown only when the camera supports it); **Save raw .jpg…** keeps a copy of the selected file.

**Save preview PNG** saves only a picture of the live video. It has no temperatures and cannot be inspected.

**When something is off:** the USB box explains it:

| Message in the USB box | What to do |
|---|---|
| *Camera storage not found over USB.* with a numbered list | Check the data cable and direct connection, wake the camera, close other programs, and check that the camera appears in File Explorer under This PC. The box checks again every 3 seconds |
| *‹name› is connected over USB, but it is not a FLIR camera.* | Another device (a phone, for example) was found. Connect the FLIR C5 or unplug the other device |
| *The camera is connected but has no .jpg captures yet.* | Press the shutter on the camera |
| *Auto-import is off: after pressing the shutter, click Import latest.* | Switch **Auto-import on shutter** on, or import by hand |
| *The live video and the camera's storage are separate USB connections…* | The video works but storage does not (or the other way round): follow the list above for the part that is missing |

Imported files then go through the same checks as in 8.3.

![Camera snapshot dialog with USB storage not found](screenshots/en/15-camera-snapshot-usb.png)
*Figure 14 — Camera snapshot with the camera's storage not found over USB: the USB box lists what to check while the live video keeps running.*

### 8.6 Calibrated Video

**For:** capturing from the PC without pressing the camera's shutter or copying files, with the camera fixed on a stand. CB Analyzer turns the FLIR C5's live USB-C video into a radiometric **`.fff`**.

**How it works:**
1. **Burst & average:** 10 video frames, about 115 ms apart, averaged to cancel video noise.
2. **Palette check:** if more than 12 % of the centre of the picture is coloured (Iron/Rainbow palette, MSX, measurement spots), the capture is refused.
3. **HUD mask:** with **Mask FLIR C5 HUD** on, the left strip (colour bar and readouts, about 15 % of the width), the top-right FLIR logo and the bottom-right menu button are stored as *no data*.
4. **Temperature mapping:** the picture is binned to the C5's `160×120` thermal grid and brightness is mapped linearly onto your locked scale: black = **Scale min**, white = **Scale max**.
5. **Standard file:** the result is a standard FLIR `.fff` (C5 Planck constants, emissivity 1.0) that goes through the same alignment and analysis as any other capture.

**Before you start:**
- The camera on a stand above the board. It must not move between the reference and later captures.
- A USB-C data cable to the PC.
- With the HUD mask on, keep the board out of the left ~15 % of the picture.

**Camera settings to check on the FLIR C5:**

| Setting | Set to | Why |
|---|---|---|
| Image mode | **Thermal only** (no MSX, no visual blend) | Edge overlays change brightness that is read as temperature |
| Palette | **Gray (White Hot)** | Brightness must rise with temperature; colour palettes are refused |
| Measurements | **Off** (no spot meters or boxes) | Markers and readouts on the picture are read as heat |
| Temperature scale | **Locked** (manual), covering the whole board, for example `20–85 °C` | An automatic scale changes from frame to frame, so the same brightness would mean different temperatures |

**Steps:**
1. Do the checks in 8.2.
2. Click **Calibrated video** (Ready screen, *Add a reference* screen, **More** menu, or the board editor's reference section).
3. Choose the FLIR camera in the **Camera** list if it is not already selected.
4. Enter **Scale min** and **Scale max** exactly as the camera shows its locked scale. The values are remembered.
5. Work down the **Checks** list until nothing is red (table below).
6. Click **Capture reference** (when the side has no reference yet) or **Capture and inspect**. To keep the file instead, click **Save .fff…**; you can open or drop it later like any other capture.

![Calibrated video dialog with all checks passing](screenshots/en/16-calibrated-video.png)
*Figure 15 — Calibrated video: camera setup steps and the live Checks list beside the picture. Every check passes; the amber item warns that the reference is a camera file.*

**When something is off:** the **Checks** box re-checks the live picture about twice a second. Red items block the capture; amber items are warnings.

| Check | Shown when | What to do |
|---|---|---|
| Video | No video from the camera (red) | Press **Start camera**; the picture area explains a missing, blocked or busy camera |
| Camera | The selected camera's name does not contain "FLIR" (amber) | Pick the FLIR C5 in the **Camera** list |
| Colour | More than 12 % of the picture is coloured (red) | Set Thermal only, Gray (White Hot) and Measurements Off on the camera |
| Uniform picture | Almost no detail (amber) | Wake the camera, close its menus, uncover the lens, aim at the board |
| Scale clipping | More than 3 % of the picture is pure white or pure black (amber) | Raise the locked maximum (white) or lower the minimum (black) on the camera, and enter the same values here |
| Scale | Max is not at least `0.5 °C` above min (red) | Fix the two values |
| Reference | The reference is a camera file, not calibrated video (amber) | For reliable results, retake the reference with Calibrated video |
| Reference scale | The reference was captured here with a different scale (amber) | Lock the camera to that scale, or click **Use the reference scale** |

![Calibrated video dialog blocked by a colour palette](screenshots/en/17-calibrated-colour-blocked.png)
*Figure 16 — The camera still sends a colour palette (Iron): the colour check is red and both capture buttons stay disabled until the palette is Gray (White Hot).*

After the capture, a message also warns if more than 2 % of the capture read at the top or bottom of the scale: hot spots or cold areas were cut off, so widen the scale and capture again.

Calibrated video captures are always aligned in **Stand** mode, whether they come from this dialog, from **Aim**, or from a saved `.fff` you open later. Feature matching is tried first; if it cannot lock, the stand alignment is used (identity plus up to `±12 px` of thermal shift) and the **Alignment** panel shows *Fixed-stand thermal alignment applied*.

### 8.7 Warnings on the Result

| Warning in the result panel | Meaning | What to do |
|---|---|---|
| **Capture and reference were taken differently** | One of them came from calibrated video and the other is a camera file, so temperatures are not measured the same way | Retake the reference (or the capture) with the same method, and for calibrated video the same locked scale |
| *Aligned in Stand mode: calibrated video has no visible-light photo…* | Handheld was selected, but a calibrated video capture is involved | Nothing; keep the camera fixed |
| **Alignment is weak** | The match with the reference is unreliable | **Align by hand** (section 6) or retake with the whole board in frame |
| *Poor match with the reference: compared anyway at the user's request* (under **Alignment is weak**) | You chose **I understand, proceed** on the poor-match warning | Check the side and board, then retake; or **Align by hand** if the board really is the same |
| *The whole board is … warmer / cooler than the reference* | Room temperature or warm-up differs, or (calibrated video) a different scale | Match the warm-up and, for calibrated video, the scale |

![Result of a calibrated video capture](screenshots/en/18-calibrated-result.png)
*Figure 17 — A calibrated video capture checked against a camera-file reference: the mixed-methods warning, and the note that Stand mode was used.*

---

## 9. Settings, Language & Custom Themes

Click the **Settings** gear icon (or press `Ctrl+,`) to configure appearance and language:

![Settings and themes dialog](screenshots/en/11-settings-themes.png)
*Figure 18 — Settings dialog with built-in themes, the example themes installed, Save a copy, the EN/RU language switcher, the update check and the user manual.*

- **Language:** Switch immediately between **English** and **Русский**.
- **Built-in Themes:**
  - **System** (default): Follows Windows light/dark mode (`Bench` or `Graphite`).
  - **Bench** (light), **Graphite** (dark), **Solder mask** (dark PCB green with gold accent), **Violet** (dark purple with gold accent), and **High contrast** (pure black/white with yellow focus).
- **Installing `.cbtheme` files:** Click **Install theme…** or drop any `.cbtheme` file anywhere in the window. Example themes (`kapton.cbtheme`, `blueprint.cbtheme`, `silkscreen.cbtheme`) are included in the repository's `themes/` folder. Click the trash icon on an installed theme card to remove it.
- **Making your own theme:** Pick a theme close to what you want, click **Save a copy…**, edit the hex colors (`#rrggbb`) in the exported JSON file, keep the filename matching `"id"`, and install it. Settings automatically warns if text-to-background contrast falls below `4.5:1`.
- **Updates:** Shows the installed version. **Check for updates** looks up the latest release on GitHub (the only time the app goes online, and only when you click it); when a newer version exists, **Download** opens its release page.
- **Help:** **Open user manual** opens this manual in your browser, in the language you have selected.
- **Measurement integrity:** Themes style the window chrome only. Thermal and difference images always use fixed scientific palettes (`Ironbow` and diverging blue/red) so colors remain consistent across benches.

![Dark Solder mask theme showcase](screenshots/en/12-theme-soldermask.png)
*Figure 19 — Solder mask dark PCB theme with ENIG gold primary action button and vivid heat findings.*

---

## 10. Keyboard Shortcuts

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

## 11. Command-Line Tool (`cb-cli`) & Troubleshooting

### Using `cb-cli` for Batch & Headless Work
The workspace also includes `cb-cli` (`crates/cb-cli`) for scripting and verification:
- **Inspect a single R-JPEG** (print Planck calibration, PiP info, and min/median/p95/max °C, optionally extracting clean RGB + thermal PNGs):
  ```powershell
  cb-cli inspect raw-data\FLIR0028.jpg --extract-dir out\f28
  ```
- **Compare two captures** and generate an offline HTML/PNG report:
  ```powershell
  cb-cli compare --golden raw-data\FLIR0024.jpg --uut raw-data\FLIR0028.jpg --side front --out reports\check
  ```
  - `--profile board.json` applies a board's settings, including its alignment mode and emissivity. It takes a plain JSON profile (the `profile` object inside a `.cbprofile` file), not the `.cbprofile` file itself.
  - `--mode fixed` or `--mode handheld` is optional and overrides the profile. Without both, `handheld` is used. Calibrated video is always aligned in `fixed` mode, and a note says so when this changes the mode.
  - The verdict, the warnings and, when the alignment did not pass, what to do about it are printed and match the report.
  - Once all input files have been opened, the report files of an earlier run are removed from the output folder, so a failed run does not leave them behind. Other files are not touched. If a path is mistyped, nothing is removed, so check the exit code before opening the report.

  | Exit code | Meaning |
  |---|---|
  | `0` | The board was compared reliably: no suspects, or suspects to check. **`0` does not mean the board is good**: read the verdict. |
  | `2` | No reliable result: the alignment is weak or too little of the board was checked. This is not a pass. The report is still written. |
  | `1` | Error: wrong arguments, an unreadable file, or captures that could not be aligned at all. No report is written. |

- **Run the built-in 7-case evaluation suite** on `raw-data/`:
  ```powershell
  cb-cli demo-suite --raw-dir raw-data --out reports\demo
  ```
  Each of the 3 repeatability cases must have no findings and a passed alignment, and each of the 4 fault cases at least one finding. The table and `index.html` show PASS or FAIL per case; if any case fails, the exit code is `1`.

### Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| **Error screen instead of a result** | The file has no usable thermal data, is damaged, or could not be aligned. | Follow the numbered steps on the screen; [section 8.3](#83-choose-a-file-or-drag-and-drop) lists every case. |
| **"Alignment is weak"** | Extreme angle, blurry shot, heavy board damage, or Stand mode used for a handheld shot. | Click **Align by hand** to place 4 corners, switch to **Handheld** mode, or retake with the full board in frame. |
| **"Poor match: this capture does not look like the reference"** | The **Front / Back** switch or the board profile does not match the board you photographed, or the shot is far off. | Check both, then click **Cancel** and capture again. Use **I understand, proceed** only if you are sure it is the same board and side. |
| **Global shift warning (`warmer` / `cooler`)** | Ambient room temperature changed or board was not soaked long enough. | Use the **Warm up** timer to match the reference soak duration. |
| **False hotspots on shiny metal** | Specular reflection from shields, connectors, or mounting rails. | Open **Edit board** and cover shiny metal with an **Ignore** mask (or tighten **Board area**). |
| **"Camera video is colorized…"** (Calibrated video) | The C5 is showing a colour palette, MSX, or measurement spots. | On the camera set **Thermal only**, palette **Gray (White Hot)**, and **Measurements Off**, then capture again. |
| **Calibrated capture is uniformly too warm or too cold** | **Scale min/max** do not match the camera's locked scale, or the scale is on auto. | Lock the scale on the C5 and enter the same min and max in the dialog. Retake the reference with the same scale. |
| **Camera not found in Aim view** | FLIR C5 unplugged, asleep, or held by another app. | Connect via USB-C, wake the camera, close other camera/video apps, and click **Start camera**. |

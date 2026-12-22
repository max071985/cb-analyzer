# CB Analyzer — User Manual & Bench Tutorial

> [!TIP]
> **Prefer a formatted offline reader?** Open [user-manual.html](user-manual.html) in any browser for a two-column layout with dark/light mode and click-to-zoom screenshots.  
> *Russian version:* [Руководство пользователя (Markdown)](user-manual.ru.md) · [Interactive HTML](user-manual.ru.html)

> [!NOTE]
> **New in 0.4.1:** **Update and restart** in **Settings** installs a new version in place and opens the app again with your work, after making a copy of your data. **Go back to an older version…** works the same way ([section 9](#9-settings-language--custom-themes)).

> [!NOTE]
> **New in 0.4.0:** a result now says when the board was not checked or the match is weak ([section 5](#step-2-read-the-verdict--hot-faults)), results made with old board settings are marked out of date, captures that fail in a batch stay listed with **Retry**, and importing a board you already have asks first ([section 4.1](#41-choosing-importing--exporting-boards)). The front and the back can each have their own **Board area**. The app tells you at start when a newer version is out, and **Settings** can take you back to an older one.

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
- **Works offline, data stays local:** All board profiles, reference captures, inspection history, and custom themes live locally on your PC. No internet connection or paid camera SDK is required. If there is a connection, the app only asks GitHub for the latest version, and you can switch that off in **Settings**.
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
   - **When the photos do not match in Stand mode:** a capture and a reference that both have a visible photo must match for the result to count. A clearly wrong side or board gets the same poor-match warning. If the photos give nothing to match on, the capture is compared by temperature only and the result is **Alignment is weak**, with the line *The photos did not match: the board and side could not be confirmed (compared by temperature only)*.
   - **Without a photo** (calibrated video), Stand mode lines the pictures up by temperature alone, searching up to `±12 px`. The result then carries the notice *Board and side were not verified*. If the best shift lies at the edge of that range, the result is weak (*Thermal alignment did not settle: move the board closer to its reference position on the stand*).
2. **Stage 2 — Thermal Parallax Polish:** Performs a fast `±3 px` truncated-L1 translation search over the board ROI to cancel residual close-range lens parallax without being pulled by localized hotspots.

### 2.3 Steep-Gradient `3×3` Spatial Envelope & Anomaly Detection
On a real PCB, temperatures can drop by `~14 °C` over a single thermal pixel next to a hot IC. Naive pixel-by-pixel subtraction (`capture − reference`) turns even a `1 px` alignment residual into a false `20 °C` dipole spike.

To prevent false positives, CB Analyzer uses a **morphological min/max spatial envelope** (`spatial_tolerance_px = 1`, i.e., a `3×3` neighborhood around each pixel):
1. For each valid pixel `(x, y)` inside the **Board area** (and outside any **Ignore** masks), it computes `[g_min, g_max]` from the reference's `3×3` neighborhood.
2. It computes the **ambient/soak shift** (`median_delta = median(capture − reference)` across the board). If the whole board is noticeably warmer or cooler than the reference, a quiet **global shift notice** appears under the verdict.
3. Each pixel is tested against `[g_min, g_max]` both **as-is** (absolute envelope) and **ambient-normalized** (`capture − median_delta` vs. `[g_min, g_max]`).
4. A pixel is **Hot** when it passes the relative limit (default `+4.5 °C`, after removing the board-wide shift) or the direct limit (default `+5.0 °C`, without removing it), or reaches the alarm temperature (default `80.0 °C`). **Cold** works the same way with `−4.5 °C` and `−5.0 °C`. The direct limits still catch an area when the whole board is much warmer or colder than the reference. If a pixel would count as both, which can only happen on such a shifted board, what sets it apart from the rest of the board wins; the alarm always counts. Pixels are grouped into 8-connected areas, and areas smaller than `min_blob_pixels` (`4 px`) are dropped.
5. In a finding, the ΔT is the largest deviation anywhere in the area. The **Capture** and **Reference** temperatures are read at one pixel, so their difference need not equal ΔT: the hottest pixel of a hot finding, and the pixel that deviates most in a cold one.
6. **Calibrated video:** a connected area at the top of the temperature scale is a hot suspect in itself, unless the reference is also at the top there. Its readings are shown with **≥**, because the real temperature may be higher, and it is never reported as cold.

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
  - **Status chips** (appear only when active): *Watching `<folder>`* (click to stop), *Camera auto-import on* (click to stop, see [section 8.5](#85-camera-snapshot-usb-import)) and *Warm-up `m:ss`* (click to cancel).
  - **Aim** button: Opens the live USB-C camera alignment coach (available when the selected side has a reference).
  - **Settings** gear icon (right): Opens themes and language settings (`Ctrl+,`).
- **Stage (center):** Shows the current workflow state (*Add your first board* → *Add a reference capture* → *Drop a capture here* → *Result viewer*).
- **Drag and drop anywhere in the window:**
  - Drop a **`.jpg` / `.jpeg`** FLIR R-JPEG (or a **`.fff`**, including one saved by **Calibrated video**) to inspect it (or to set it as the reference if the current side has none yet — drop a single file for a reference).
  - Drop a **`.cbprofile`** file to import a shared board profile.
  - Drop a **`.cbtheme`** file to install and immediately apply a theme.

> [!NOTE]
> **First launch (development builds):** If the database is empty and the repository's `raw-data/` folder is present, CB Analyzer preloads **Default PCB (FLIR C5) Rev A** with front (`FLIR0024.jpg`) and back (`FLIR0026.jpg`) references so you can test inspections right away.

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
- **Importing a board you already have** opens **This board already exists**, which says what replacing would change:
  - **Import as a copy** keeps both. If the name is taken, the copy gets a number after it.
  - **Replace** takes the settings and references from the file. A reference that the file does not have is removed, and results on screen for this board are cleared.
  - **Cancel** changes nothing.
- **Unusual settings are listed.** If the imported board's **Advanced limits** differ from a new board's, the values are shown in that dialog, or, for a board you did not have, under **Unusual settings in this board** after the import. Check them before you trust a result.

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
   - While the editor is open, captures from the watched folder or the camera's auto-import go to the side showing. A side without a reference takes the capture. A side that has one asks **Replace the front reference with ‹file›?** with **Keep** and **Replace**; only the latest capture is offered. A capture you choose or take yourself in the editor replaces the reference without asking.
3. **Drawing Tools (above the clean RGB image):**
   - **Select:** Click any shape to select it. Drag to move, drag a corner handle to resize, use arrow keys (`Shift+Arrow` for larger steps) to nudge, or press `Delete` to remove a component/ignore zone.
   - **Board area (green):** Drag around the PCB interior. Only pixels inside this region are inspected—use it to exclude the ESD mat, cables, or shiny frame edges. **Each side can have its own area:** the back starts with the front's (*same as the front*) until you draw one there, and **Use the front's area** undoes that. Once the back has a reference, changing the front's area leaves the back's alone. Captures are lined up with the reference first, so the area follows a board that was framed differently.
   - **Component (amber):** Drag around a key IC, regulator, or subsystem and rename it in the right-hand list (e.g., `U1 Power IC`). Any anomaly overlapping this box is labelled with its name.
   - **Ignore (dashed red):** Drag over shiny metal shields, bare connectors, or components that are normally hot/reflective on that side. Findings inside an ignored area are skipped.
4. **Detection (expandable section on the right):**
   - **Default shooting mode:** `Handheld` or `On a stand`.
   - **Warm-up:** Soak time in seconds (e.g., `60 s`) used by the bench warm-up timer.
   - **Hot threshold:** Temperature rise above the reference, measured against the rest of the board (default `4.5 °C`, up to `200`). Lower values catch subtler heating.
   - **Cold threshold:** A negative number (default `−4.5 °C`, down to `−200`); typing it without the minus means the same. Values closer to zero catch smaller under-heating differences.
   - Raising a threshold beyond the matching direct limit moves that limit with it, and lowering it again puts the limit back. A note under the field says so, and also when the direct limit is the tighter of the two and therefore decides.
5. **Advanced limits (expandable section below):** marked **Changed** when any value differs from a new board's.

   | Setting | Default | Allowed | What it does |
   |---|---|---|---|
   | **Hot limit, direct difference** | `5 °C` | above 0, up to 200 | Flags spots this much hotter than the reference, without allowing for a warmer board |
   | **Cold limit, direct difference** | `−5 °C` | below 0, down to −200 | The same for colder spots |
   | **Alarm temperature** | `80 °C` | 1 to 500 | Anything this hot is flagged, whatever the reference shows, and also where it is blank |
   | **Smallest spot** | `4 px` | 1 to 200 | Smaller areas are ignored |
   | **Edge tolerance** | `1 px` | 0 to 16 | How far the reference may be shifted before a difference counts |
   | **Emissivity override** | empty | 0.05 to 1 | Empty uses the value stored in each capture; has no effect on calibrated video |
6. Click **Save** (or **Delete board**, which asks for confirmation and does not touch your original JPEG files on disk). If you changed limits, emissivity or zones, results already on screen for this board are marked out of date (see [step 4](#step-4-cold-faults--clear-boards)).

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

**Several captures at once.** If one capture in a batch fails while others go through, the failures stay listed as **‹N› captures failed**, each with **Retry**; **Dismiss** hides the list. The same applies to captures that arrive by themselves, so a failure is not lost when the next file comes in. A capture that belongs to a board or side you are not looking at is announced with a **Go there** button. An inspection that has not finished after 3 minutes is given up with an error; **Try again** runs the same file again.

### Step 2: Read the Verdict & Hot Faults
When inspection finishes, the stage displays the board and the right-hand panel summarizes the verdict:

![Hot fault inspection](screenshots/en/04-inspect-hot.png)
*Figure 4 — Hot fault in U1 Power IC (+25.2 °C beyond envelope, 53.9 °C peak), zoomed 3.0× with floating cursor readout and back-side link.*

- **Headline:** The verdict. Read it before the list (table below).
- **Global shift notice:** If the entire board is warmer or cooler than the reference (here `3.7 °C cooler`), a note reminds you to check ambient temperature and warm-up time.
- **Caution notices:** Anything that limits what the result can tell you is shown under the headline (second table below).
- **Findings list:** Click any row (or press `↑` / `↓`, or click a numbered box on the image) to select it. The stage smoothly zooms in on the finding (showing the `3.0×` reset chip in the top-left) and expands the row with:
  - **Capture** peak temperature (`53.9 °C`), **Reference** peak (`31.2 °C`), and **Area** (`65 px`).
  - Matched **Component zone** (`U1 Power IC`).
  - **Triage hints** (e.g., checking resistance-to-ground on adjacent rails for shorted MLCCs before replacing the hot IC).
  - **Through-board link** (`Also on the back: no. 1`) if the opposite side was also inspected and has a matching anomaly.
- **Floating cursor readout:** Hover anywhere over the image to see a live readout chip under the pointer: Capture °C, Reference °C, raw Difference, Beyond envelope ΔT, and the matched Zone name. Where nothing was compared, it says **Not checked**.

| Headline | What it means |
|---|---|
| **Not checked** | Less than half of the board area could be compared. This is not a pass: check the masks and the board area, or reframe. |
| **Alignment is weak** | The match with the reference is unreliable. Findings may be wrong, and an empty list proves nothing. |
| **‹N› suspects** | Areas beyond the thresholds. They are also shown when less than half was compared, if the alignment is good. |
| **No suspects found, but only part of the board was checked** | Nothing in the part that was compared: some of the board was out of the frame or has no temperature in the reference. |
| **No suspects found** | Nothing beyond the thresholds. |

| Notice | What to do |
|---|---|
| *‹N›% of the board area has no temperature in the reference and was not checked.* | Retake the reference with the whole board measured |
| *‹N›% of the board area was outside this capture and could not be checked…* | Move back or reframe |
| *Emissivity differs…* / *Reflected temperature differs…* | Use the same camera setting for the reference and the capture |
| *‹N› px reached the top of the scale (‹max›)…* | Raise the scale maximum and capture again (calibrated video) |
| *Board and side were not verified: the capture was lined up by temperature only…* | Check that the board and side are the reference's |

In a finding, **≥** before a temperature or ΔT means the reading is at the top of a calibrated video scale. Pixels that were not compared are striped grey on the **Heat** and **Difference** layers and in the exported report.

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
*Figure 5 — Difference layer (−20 to +20 °C diverging scale) with expanded Alignment metrics (88% confidence, 49 of 53 matches, 1.18 px error).*

- **Zoom & Pan:** Scroll the mouse wheel to zoom toward the cursor (up to `8×`), drag to pan, double-click or click the top-left `3.0×` chip to reset to `1×`.
- **Alignment disclosure:** Expand **Alignment** in the right panel to inspect confidence (`88%`; not shown after **Align by hand**), inlier matches (`49 of 53`), reprojection error (`1.18 px`), scale (`1.062×`), rotation (`0.4°`), and shift (`10.0 px`). Its notes name what to move, for the camera or the board: *Shift camera left (or board right)*.
- **Recent disclosure:** Expand **Recent** to review the last inspections for this board. A result that was weak or not checked is marked *weak* or *not checked*, so its finding count is not mistaken for a clean one.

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

- **Exporting a report:** Open the **More (`…`)** menu next to **Next capture** (or press `Ctrl+E`) and choose **Export report** to save a self-contained offline HTML + PNG comparison report (`report.html`, `report.json`, `delta_map.png`, `golden_thermal.png`, `uut_thermal.png`, `overlay_rgb.png`). The report opens with the verdict and the same cautions. Each export makes its own new folder inside the one you pick, named after the board, the side and the time (UTC), so an earlier report is not overwritten.
- **Out-of-date results:** After you change a board's limits, emissivity, board area or zones, a result made earlier shows **Board settings changed since this inspection**. Click **Inspect again** to run the same file with the new settings. Until then **Export report** and **Align by hand** are unavailable.

---

## 6. Manual 4-Point Alignment (`Align by hand`)

If a board is heavily damaged, charred, or shot at an extreme angle and automatic feature matching fails—or if the panel warns **Alignment is weak**—you can align the capture manually:

1. Click **Align by hand** (either directly under the *Alignment is weak* warning or in the **More (`…`)** menu).
2. Side-by-side **Capture** and **Reference** RGB panes open:

![Manual 4-point alignment](screenshots/en/09-manual-align.png)
*Figure 9 — Side-by-side 4-corner placement. Drag points or nudge with arrow keys; <kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes the last point.*

3. Click the **same four corners** of the board on both pictures, in the same order (the prompt at the top guides you corner by corner, alternating between Capture and Reference). The **Capture** pane shows the capture as taken, not the automatically aligned picture.
4. Drag any placed point to fine-tune it, or select a point and nudge it with the arrow keys (`Shift+Arrow` for bigger steps). Press `Ctrl+Z` or click **Undo** to step back.
5. Click **Apply** to re-warp and re-analyze the capture using your 4-point homography.

Corners that would mirror or badly distort the capture, or that lie on one line, are refused with **Could not align by hand**, and the previous result stays. No match percentage is shown for a manual alignment, because four points always fit exactly: check the result by eye, for example with **Compare**. If another result replaces this one while you are marking corners, the window closes and nothing is applied.

---

## 7. Live Camera Aiming Coach (`Aim`)

When your FLIR C5 is connected over USB-C and exposed as a UVC webcam, click **Aim** in the top bar to line up the camera with the reference before pressing the shutter:

![Live camera aiming view](screenshots/en/10-live-aim.png)
*Figure 10 — Aim view: reference edge outline, Board area box, Handheld/Stand toggle, outline slider, sound cue, USB storage status, and the Capture calibrated (.fff) panel.*

- **Reference outline:** Draws the reference board's edge wireframe over the live video feed. Adjust its visibility with the **Reference outline** slider.
- **ROI & Live Quad:** Shows the **Board area** rectangle and, once the board is recognized, a live quadrilateral around the detected board (amber while adjusting, green when locked).
- **One big instruction:** The panel gives a single readable-from-a-metre cue (*Move closer*, *Move back*, *Shift camera left/right/up/down*, *Rotate X°*, *Hold steady*, or **Locked. Press the shutter.**) plus a **Match %** progress bar.
- **Sound:** Toggle **Sound** on for subtle audio pitch cues as match confidence rises and a lock tone when aligned.
- **Capture without the shutter:** **Capture calibrated (.fff)** takes a calibrated video capture from the same feed and inspects it straight away. It uses the scale fields in the Aim panel, is blocked while the picture is in colour, says under the scale fields when the scale clips, and always aligns in **Stand** mode (see [section 8.6](#86-calibrated-video)). If the fields differ from the scale the reference was captured with, the panel says so and offers **Use the reference scale**.
- **Troubleshooting:** If Windows blocks the camera, another app is using it, or the cable is unplugged, the panel explains what to check and provides **Start camera** / **Camera** selector controls. If the camera you chose earlier is missing, it says **The chosen camera is not connected** instead of quietly switching to another one: reconnect it, pick another, or click **Use the default camera**. Click **Back to inspection**, **Aim** again, or **Home** to exit; the camera picture stops automatically.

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

**Aim** (section 7) is not a capture method of its own: it helps you line up a handheld camera before you press the shutter. Its **Capture calibrated (.fff)** button takes a calibrated video capture with the scale fields in the Aim panel. It runs the colour, scale and clipping checks from 8.6, shows the first problem under the scale fields, and says when the scale differs from the reference's. It does not check which camera is selected or whether the reference is a camera file; for those, use the **Calibrated video** dialog.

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

**Choose another capture** is the main button on the error screen. **Try again** runs the same file again the same way. **Retry in Stand mode** appears only when the failed attempt used Handheld mode; it runs the file with the stand alignment, which can still refuse it or mark the result weak (section 2.2). Use it only when the camera really was fixed above the board.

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

The warning appears in both **Handheld** and **Stand** mode when the capture and the reference both have a visible photo. Calibrated video has none, so it is lined up by temperature instead (section 8.6). Some captures of the wrong side match so few points that there is nothing to measure: in Handheld mode they show the error screen *The capture could not be lined up with the reference*, and in Stand mode they give a result headed **Alignment is weak**.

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
| *Stopped watching ‹folder›.* with the reason | The folder was removed, renamed or replaced, could not be reached for 15 seconds, or watching failed | Restore the folder or the connection and click **Watch again**, then drop any files saved meanwhile on the window |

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
   - leave **Auto-import on shutter** on (it starts on) and press the shutter on the camera: the new `.jpg` is imported and inspected (or saved as the reference), **or**
   - pick a file in **Captures on camera** and click **Import latest (.jpg)** / **Import selected (.jpg)**.
5. Optional: **Take snapshot** fires the shutter from the PC (shown only when the camera supports it); **Save raw .jpg…** keeps a copy of the selected file.

**Which file is imported.** The list is read again before importing, so **Import latest** takes the newest file on the camera. The line under the list shows **Newest:** or **Selected:** with the file name and time. If the file you picked is no longer there, nothing is imported.

**Auto-import keeps running.** Once a shutter press has been imported, auto-import stays on after you leave the window, and the top bar shows **Camera auto-import on**; click it to stop. If you close the window before anything was imported, it stops. Auto-import works only with a FLIR camera. If you connect a different FLIR, the captures already on it are left alone and only new ones are imported.

**Save preview PNG** saves only a picture of the live video. It has no temperatures and cannot be inspected.

**When something is off:** the USB box explains it:

| Message in the USB box | What to do |
|---|---|
| *Camera storage not found over USB.* with a numbered list | Check the data cable and direct connection, wake the camera, close other programs, and check that the camera appears in File Explorer under This PC. The box checks again every 3 seconds |
| *‹name› is connected over USB, but it is not a FLIR camera.* | Another device (a phone, for example) was found. Connect the FLIR C5 or unplug the other device |
| *The camera is connected but has no .jpg captures yet.* | Press the shutter on the camera |
| *Auto-import is off: after pressing the shutter, click Import latest.* | Switch **Auto-import on shutter** on, or import by hand |
| *The live video and the camera's storage are separate USB connections…* | The video works but storage does not (or the other way round): follow the list above for the part that is missing |
| *Could not read the files on the camera.* | Check the cable, wake the camera and click **Try again** |
| *Auto-import is not running* / *could not start* / *stopped*, with the reason | Fix the cause and click **Try again** |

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
| Video | No video from the camera (red) | Press **Start camera**; the picture area explains a missing, blocked or busy camera, including a chosen camera that is not connected |
| Camera | The selected camera's name does not contain "FLIR" (amber) | Pick the FLIR C5 in the **Camera** list |
| Colour | More than 12 % of the picture is coloured (red) | Set Thermal only, Gray (White Hot) and Measurements Off on the camera |
| Uniform picture | Almost no detail (amber) | Wake the camera, close its menus, uncover the lens, aim at the board |
| Scale clipping | More than 3 % of the picture is pure white or pure black, or a smaller patch of at least about 9 thermal pixels is (amber) | If it is part of the board, raise the locked maximum (white) or lower the minimum (black) on the camera, and enter the same values here |
| Scale | Max is not at least `0.5 °C` above min (red) | Fix the two values |
| Reference | The reference is a camera file, not calibrated video (amber) | For reliable results, retake the reference with Calibrated video |
| Reference scale | The reference was captured here with a different scale (amber) | Lock the camera to that scale, or click **Use the reference scale** |

![Calibrated video dialog blocked by a colour palette](screenshots/en/17-calibrated-colour-blocked.png)
*Figure 16 — The camera still sends a colour palette (Iron): the colour check is red and both capture buttons stay disabled until the palette is Gray (White Hot).*

After the capture, a message also warns when 9 or more thermal pixels read at the top or bottom of the scale: a *small area* up to 2 % of the capture, or the share above that. Hot spots or cold areas may have been cut off, so widen the scale and capture again.

Calibrated video captures are always aligned in **Stand** mode, whether they come from this dialog, from **Aim**, or from a saved `.fff` you open later. Feature matching is tried first; if it cannot lock, the stand alignment is used (identity plus up to `±12 px` of thermal shift), the **Alignment** panel shows *Fixed-stand thermal alignment applied*, and the result notes that board and side were not verified. If the shift does not settle within that range, the result is **Alignment is weak**.

### 8.7 Warnings on the Result

| Warning in the result panel | Meaning | What to do |
|---|---|---|
| **Capture and reference were taken differently** | One of them came from calibrated video and the other is a camera file, so temperatures are not measured the same way | Retake the reference (or the capture) with the same method, and for calibrated video the same locked scale |
| *Aligned in Stand mode: calibrated video has no visible-light photo…* | Handheld was selected, but a calibrated video capture is involved | Nothing; keep the camera fixed |
| **Alignment is weak** | The match with the reference is unreliable | **Align by hand** (section 6) or retake with the whole board in frame |
| *Poor match with the reference: compared anyway at the user's request* (under **Alignment is weak**) | You chose **I understand, proceed** on the poor-match warning | Check the side and board, then retake; or **Align by hand** if the board really is the same |
| *The whole board is … warmer / cooler than the reference* | Room temperature or warm-up differs, or (calibrated video) a different scale | Match the warm-up and, for calibrated video, the scale |
| *The photos did not match: the board and side could not be confirmed…* | Stand mode could only compare temperatures | Check the side and board, then retake; or **Align by hand** |
| *Thermal alignment did not settle…* | The board is too far from where it was for the reference | Put it back in the reference position and capture again |
| **Board settings changed since this inspection** | The result was made with the old settings | **Inspect again** |

The verdicts and caution notices are listed in [section 5](#step-2-read-the-verdict--hot-faults).

![Result of a calibrated video capture](screenshots/en/18-calibrated-result.png)
*Figure 17 — A calibrated video capture checked against a camera-file reference: the mixed-methods warning, and the note that Stand mode was used.*

---

## 9. Settings, Language & Custom Themes

Click the **Settings** gear icon (or press `Ctrl+,`) to configure appearance and language:

![Settings and themes dialog](screenshots/en/11-settings-themes.png)
*Figure 18 — Settings dialog with built-in themes, the example themes installed, Save a copy, the EN/RU language switcher, the update settings and the way back to older versions.*

- **Language:** Switch immediately between **English** and **Русский**.
- **Built-in Themes:**
  - **System** (default): Follows Windows light/dark mode (`Bench` or `Graphite`).
  - **Bench** (light), **Graphite** (dark), **Solder mask** (dark PCB green with gold accent), **Violet** (dark purple with gold accent), and **High contrast** (pure black/white with yellow focus).
- **Installing `.cbtheme` files:** Click **Install theme…** or drop any `.cbtheme` file anywhere in the window. Example themes (`kapton.cbtheme`, `blueprint.cbtheme`, `silkscreen.cbtheme`) are included in the repository's `themes/` folder. Click the trash icon on an installed theme card to remove it.
- **Making your own theme:** Pick a theme close to what you want, click **Save a copy…**, edit the hex colors (`#rrggbb`) in the exported JSON file, keep the filename matching `"id"`, and install it. Settings marks a theme **Low contrast** when any colour that carries information (main and secondary text, hot, cold, good, caution, or the accent button's label) falls below `4.5:1`. The app adjusts those colours on screen so they can be read; the theme file is not changed.
- **Updates:** Shows the installed version. At start the app asks GitHub for the latest version, and **Version ‹X› is available** appears in the top bar if there is a newer one. Click it to see the update here, or **×** to hear nothing more about that version. Without internet nothing is shown. Turn off **Check when the app starts** and the app goes online only when you click **Check for updates** or open the list of older versions. **Update and restart** installs it (see below). A copy that cannot replace itself offers **Download** instead, which opens your browser. A build newer than the latest release is reported as such.
- **Installing an update:** Click **Update and restart**. The app downloads the new version, checks it, makes a copy of your data, closes, and opens again as the new version. You can **Cancel** until the download is complete. There is no installer to click through; only a copy installed from the `.msi` package has Windows ask for permission.
  - **What stays:** Boards, references, history, themes and settings stay where they are. The board, the side, its results, failed captures and the watched folder are opened again. Results are made again from their capture files, so each appears once more in the history. A result aligned by hand is not reopened; it is in the history.
  - **If it does not work:** The version you had opens again and says why. Nothing is lost.
  - **The copy:** Before every update your data is copied to the `backups` folder inside the data folder, and the last three copies are kept. If the copy cannot be made, the update does not start. The data folder is `data` next to the program for a portable copy, and `%LOCALAPPDATA%\com.cbanalyzer.desktop` otherwise.
  - **Bringing a copy back:** Close CB Analyzer. In the data folder, move `cb_analyzer.db`, `cb_analyzer.db-wal`, `cb_analyzer.db-shm` and the folders `blobs` and `camera-imports` (those that exist) somewhere else. Then copy everything from the backup into the data folder.
- **Going back:** If an update gets in your way, click **Go back to an older version…** and **Install** next to the one you want. It works like an update: your data is copied first and stays.
  - Versions up to 0.3.1 use one board area for both sides. Saving a board there removes the back's own area.
  - Versions up to 0.4.0 cannot update themselves. To return from one, click **Download** there. Close CB Analyzer, then run the installer, leaving **Delete the application data** unticked if it offers to uninstall, or unzip a portable copy over its folder, keeping `data`.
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
| **Inspection (Result)** | <kbd>Ctrl</kbd> + <kbd>E</kbd> | Export HTML report (not while the result is out of date) |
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
| **"Alignment is weak"** | Extreme angle, blurry shot, heavy board damage, Stand mode used for a handheld shot, or (Stand) the wrong board or side. | Check the board and side first. Then click **Align by hand** to place 4 corners, switch to **Handheld** mode, or retake with the full board in frame. |
| **"Not checked"** | Less than half of the board area could be compared. | Check **Board area** and **Ignore** masks, and get the whole board in the frame. |
| **"Poor match: this capture does not look like the reference"** | The **Front / Back** switch or the board profile does not match the board you photographed, or the shot is far off. | Check both, then click **Cancel** and capture again. Use **I understand, proceed** only if you are sure it is the same board and side. |
| **Global shift warning (`warmer` / `cooler`)** | Ambient room temperature changed or board was not soaked long enough. | Use the **Warm up** timer to match the reference soak duration. |
| **False hotspots on shiny metal** | Specular reflection from shields, connectors, or mounting rails. | Open **Edit board** and cover shiny metal with an **Ignore** mask (or tighten **Board area**). |
| **"Camera video is colorized…"** (Calibrated video) | The C5 is showing a colour palette, MSX, or measurement spots. | On the camera set **Thermal only**, palette **Gray (White Hot)**, and **Measurements Off**, then capture again. |
| **Calibrated capture is uniformly too warm or too cold** | **Scale min/max** do not match the camera's locked scale, or the scale is on auto. | Lock the scale on the C5 and enter the same min and max in the dialog. Retake the reference with the same scale. |
| **Camera not found in Aim view** | FLIR C5 unplugged, asleep, or held by another app. | Connect via USB-C, wake the camera, close other camera/video apps, and click **Start camera**. |
| **Shutter presses are not imported** | Auto-import is off or has stopped, or the USB device is not a FLIR camera. | Open **Camera snapshot**, read the USB box, and click **Try again** or switch **Auto-import on shutter** on. |

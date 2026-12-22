# Circuit Board Thermal Analyzer (`cb-analyzer`) — Architecture Specification

## 1. Goals & Hardware Baseline

`cb-analyzer` is a local-first, offline-capable diagnostic tool for electrical engineers and repair technicians analyzing powered printed circuit boards (PCBs) against known-good ("Golden") baselines.

### Hardware & Environment Constraints
- **Workstation:** Windows x86_64 PC, 16 GB RAM, CPU-only (no discrete GPU), offline / no internet required.
- **Primary Sensor (Owned Hardware, $0 extra cost):** **Teledyne FLIR C5** (`160×120` LWIR microbolometer, NETD `< 70 mK`, `±3°C` absolute accuracy, `640×480` visible RGB camera, firmware `2.23.31`).
- **Software Stack:** 100% Pure Rust (`#![forbid(unsafe_code)]` in `cb-core`, zero C++/OpenCV FFI, zero paid SDKs), packaged for desktop via **Tauri v2 + React/TypeScript** (Milestone 2) with optional LAN/multi-branch sync (Milestone 3).

### Why Radiometric FFF Extraction Is Mandatory
Inspection of `raw-data/FLIR0024.jpg`–`FLIR0035.jpg` shows that the rendered JPEG pixels displayed on the FLIR C5 screen are auto-ranged, lossy, and cluttered with UI overlays (logo, colorbar, crosshairs, PiP box):
- In `FLIR0028.jpg` (faulty Board B), the screen colorbar clipped at `33.1°C`, while the embedded 16-bit radiometric layer reveals **`55.6°C`** (`>22°C` of hidden thermal signal).
- In `FLIR0032.jpg` (faulty Board C), auto-ranging stretched `23.7–29.8°C` across the bright yellow palette, masking a **`-12.5°C` cold/unpowered rail** relative to the golden baseline (`39.6°C`).

Every saved FLIR C5 R-JPEG contains an `APP1 FLIR\0` **FFF** container with:
1. **Record `0x01` (`RawData`):** Lossless 16-bit `160×120` grayscale PNG (note: FLIR packs little-endian `u16` counts inside the big-endian PNG stream).
2. **Record `0x0E` (`EmbeddedImage`):** Clean `640×480` RGB JPEG without any thermal overlay or HUD.
3. **Record `0x20` (`CameraInfo`):** Emissivity, reflected/atmospheric temperature, and Planck constants (`R1, R2, B, F, O`) for exact `u16 → °C` conversion.
4. **Record `0x2A` (`PiPInfo`):** `Real2IR` scale and `(OffsetX, OffsetY)` mapping between `160×120` thermal and `640×480` visible coordinates.

### `CaptureSource` Abstraction (Zero-Cost Today, Live-Ready Tomorrow)
Because the FLIR C5's plain USB-C UVC stream (9 Hz) is non-radiometric and live radiometric streaming requires a paid FLIR Atlas SDK + firmware `≥ 3.32.32`, ingestion is isolated behind a `CaptureSource` trait:
- **Milestone 1 (`FlirRjpegSource`):** Reads saved FLIR C5 R-JPEG files directly (USB Mass Storage / folder watch) with `$0` hardware/SDK cost.
- **UVC live coach:** Plain UVC drives the optional visual alignment coach (`Aim`, Milestone 2).
- **Calibrated UVC capture (`cb_core::uvc`):** A pseudo-radiometric path that needs no SDK. The desktop app grabs a burst of 10 grayscale (White Hot) UVC frames, `build_calibrated_uvc_fff` rejects colorized streams, masks the C5 HUD, averages and bins them to `160×120`, maps luma linearly onto the user's locked on-camera scale (`t_min_c..t_max_c`), and `encode_calibrated_fff_bytes` writes a standard `.fff` (C5 Planck constants, records `0x01` + `0x20`, no visible image). The result goes through the normal `decode_flir_rjpeg_bytes` path, which synthesizes a visual from the thermal frame. With no real visible photo RootSIFT may not lock, so `align_to_golden` in `Fixed` mode falls back to identity plus a `±12 px` thermal translation polish, and `run_inspection_from_path` switches to `Fixed` whenever the capture or the reference carries `UVC_CALIBRATED_CAMERA_MODEL` (reported back as `forced_stand`). `InspectionPayload` also returns both camera models so the UI can warn when a calibrated capture is compared with an R-JPEG reference. Accuracy depends on the scale the user enters; emissivity is fixed at 1.0.
- **Capture guidance:** the desktop UI turns failures into guided steps: decode and alignment errors are classified on the error screen (`views/inspect/guide.ts`, with *Retry in Stand mode*), the calibrated video dialog runs a live pre-flight on sampled frames (`views/live/usePreflight.ts`, mirroring the backend's colour rule) and reports scale clipping after capture, USB import explains missing or non-FLIR storage, and `start_watch_folder` returns a `FolderSummary` so a parent folder or a folder of screenshots is pointed out.
- **Future Adapters (`UvcRadiometricStream`):** Any future live-radiometric USB thermal camera plugs into the same `CaptureSource` trait without changing alignment, analysis, or profile schemas.

---

## 2. Dual-Mode Alignment Design (`Fixed` vs. `Handheld`)

Operators select either **Fixed** or **Handheld** mode per capture session:

### Mode A: Fixed Position (Overhead Stand / Jig)
- **Physical Setup:** FLIR C5 mounted on a fixed overhead stand over an ESD mat (optionally with corner fiducials) and a standardized power-on soak timer.
- **Software Workflow:**
  1. Loads the active Board Profile's reference wireframe/edge overlay onto the preview.
  2. Runs RGB-driven SIFT/RootSIFT + RANSAC homography against the Golden RGB.
  3. Enforces tight **Fixed** quality gates (`inliers >= 12`, `mean_reproj_err <= 2.0 px`, `scale` in `0.94..1.06`, `center_shift <= 45 px`).
  4. Rejects mis-seated boards with directional feedback rather than producing noisy `ΔT` maps.

### Mode B: Handheld Mode (Guided Alignment & Auto-Capture Ready)
- **Core Problem Solved:** Handheld captures drift in X/Y/rotation and **distance**, which alters close-range parallax between the FLIR C5's offset IR and RGB lenses.
- **Software Workflow:**
  1. **Guidance & Distance Lock:** Computes scale ratio, center shift, and rotation from feature matching; outputs live directional cues (e.g., *"Move closer (+6%)"*, *"Shift camera right"*, *"Locked — ready"*). Locking scale within `±3%` stabilizes close-range parallax.
  2. **Quality Gate & Burst Selection (Live Mode):** When connected to a live stream, triggers automatically once alignment confidence, scale, tilt, and sharpness pass for ~300 ms, selecting the sharpest frame from a short burst.
  3. **Post-Capture R-JPEG Mode (FLIR C5):** Applies percentile contrast normalization + RootSIFT (`mutual: true`, automatic `mutual: false` fallback) + RANSAC homography with wider handheld tolerances (`scale` in `0.85..1.18`, `center_shift <= 120 px`, `reproj_err <= 2.5 px`), plus a manual 4-corner fallback in the UI if a heavily charred board fails auto-registration.

### Thermal-to-Visual Coordinate Mapping (2-Stage Alignment)
1. **Stage 1 (RGB Homography):** `H_rgb` (`uut_rgb → golden_rgb`) is mapped into thermal pixel coordinates via the FLIR `PiPInfo` affine transform `M_t2v` (plus per-profile `parallax_offset`):
```
H_thermal = inv(M_t2v) * H_rgb * M_t2v
```
2. **Stage 2 (Robust Thermal Parallax/Skew Polish):** A fast `±3 px` truncated-L1 translation search (`min(|ΔT - median|, 2.5°C)`) over the board ROI refines `H_thermal` to cancel residual close-range lens parallax and 9 Hz shutter-press temporal skew without being pulled by localized faults.

UUT temperatures are backward-warped (`inv(H_thermal)`) into Golden thermal coordinates using bilinear interpolation; out-of-bounds pixels become `NaN` and are excluded from analysis.

---

## 3. Steep-Gradient Spatial Envelope & Anomaly Detection

### The Steep-Edge Dipole Problem
In `FLIR0028.jpg` vs `FLIR0029.jpg` (two handheld shots of the same faulty board taken 7 seconds apart), the faulty IC peaks at `55.6–56.3°C` right next to `41.6°C` one pixel away (`~14°C/pixel` gradient). Even a `~1 px` residual parallax shift causes naive pixel-by-pixel subtraction (`uut[x,y] - gold[x,y]`) to report a **`21°C` false residual spike** next to the IC.

### Morphological Min/Max Envelope Solution
For each valid ROI pixel `(x, y)` and `spatial_tolerance_px = r` (default `1`, i.e., `3×3` neighborhood):
1. Compute `[g_min, g_max]` of `golden.temp_c` over `[x-r..=x+r] × [y-r..=y+r]`.
2. Compute **ambient/soak shift** `median_delta = median(uut - gold)` across valid ROI pixels.
3. Evaluate both **Absolute Envelope ΔT** (`uut` vs `[g_min, g_max]`) and **Ambient-Normalized Envelope ΔT** (`uut - median_delta` vs `[g_min, g_max]`):
   - If `val > g_max` → `val - g_max`
   - If `val < g_min` → `val - g_min`
   - Otherwise → `0.0`
4. Classify **Hot** pixels (`env_abs >= hot_abs_delta_c` OR `env_rel >= hot_rel_delta_c` OR `uut >= max_temp_alarm_c`) and **Cold** pixels (`env_abs <= cold_abs_delta_c` OR `env_rel <= cold_rel_delta_c`). The absolute limits keep working on a board that is shifted as a whole. A pixel that satisfies both is decided by the median-relative value (Hot if `env_rel >= hot_rel_delta_c`, otherwise Cold); the alarm temperature always counts as Hot. Pixels at the top of a calibrated-video scale are never Cold.
5. Group each polarity into 8-connected components and drop those `< min_blob_pixels`. In calibrated video, a component of pixels at the top of the scale is a Hot suspect unless the reference is at the top there too.
6. A finding's `ΔT` is the largest deviation in the component. Capture and reference temperatures are read at a single pixel: the hottest one (Hot) or the most deviating one (Cold).
7. Derive the verdict: **Not checked** when less than half of the board area could be compared (suspects still count if alignment passed), then **Weak** when alignment did not pass, then **Suspects** or **Clear**. Notices qualify the result: reference gaps, differing emissivity or reflected temperature, readings at the scale top, and a board not verified because only temperatures were compared.
8. **Front/Back Through-Board Correlation:** Mirrors back-side normalized X (`1.0 - x`) onto front-side coordinates to link through-board hotspots (e.g., an overloaded IC heating both sides of the PCB).

---

## 4. Board Profiles & 3-Tier Progressive Enrichment

Each PCB model/revision has an independent **Board Profile** (`BoardProfile`) managed by the engineer:
- **Tier 0 (Day 1, No Schematics):** Golden Front/Back baseline + Board ROI + specular metal exclusion masks + thresholds + capture SOP (`soak_time_s`, `expected_voltage_v`). Delivers immediate `~90–95%` thermal localization.
- **Tier 1 (Engineer Zones + Repair Memory, No Schematics):** Functional zone rectangles (`BoardZone`) drawn on the Golden RGB + local SQLite **Case-Based Reasoning (CBR)** repair log mapping past thermal signatures to confirmed root causes and fixes (`~60–80%` recurring fault prediction).
- **Tier 2 (Optional Schematics / Boardview):** Attach `.brd`/`.fz`/`.bv` (OpenBoardView) or CAD/netlist/PDF files when available to traverse electrical nets and break the "secondary heat trap" (e.g., linking a hot regulator to a shorted downstream decoupling capacitor).

---

## 5. Offline-First Desktop & Multi-Branch Company Scaling

- **Workstation (Offline-First):** All profiles, Golden baselines, thermal captures, and repair logs live locally in **SQLite** + content-addressed blob storage. Works 100% offline with `< 300 MB` RAM.
- **Air-Gapped Sharing:** Profiles export/import as self-contained `.cbprofile` archives.
- **Updates:** The app downloads the build for its own kind of installation (setup program, MSI or portable archive) from GitHub Releases, checks its SHA-256, backs up the data folder and hands over to a copy of itself. That helper waits for the app to close, replaces the program files and starts the app again whether or not that worked. The data folder is never moved. See `install.rs` and `updater.rs`.
- **Company / Multi-Branch Sync (Milestone 3):** Optional **Axum + PostgreSQL** hub server on the shop LAN or corporate VPN. Workstations push/pull profile updates and verified repair cases via delta sync while remaining fully functional offline.

---

## 6. Implementation Roadmap

1. **Milestone 1 (Current):** Pure-Rust `cb-core` engine + `cb-cli` + offline HTML/PNG comparison reports + integration tests verified on `raw-data/FLIR0024.jpg`–`FLIR0035.jpg`.
2. **Milestone 2:** Tauri v2 + React/TypeScript desktop app, SQLite profile/zone editor, manual 4-point alignment override, and optional UVC live alignment coach.
3. **Milestone 3:** SQLite CBR repair memory, optional Boardview/schematic netlist linker, and Axum + PostgreSQL LAN/enterprise sync hub.

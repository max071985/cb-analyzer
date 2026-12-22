import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AlignmentMode,
  AnalysisReport,
  BoardProfile,
  BoardSide,
  BundlePreview,
  CameraCaptureItem,
  CameraCaptureList,
  CameraDeviceInfo,
  GoldenPreviewPayload,
  ImportPolicy,
  ImportedCameraCapture,
  InspectionPayload,
  InspectionRecord,
  LiveAlignmentScore,
  ProfileRecord,
  ReleaseEntry,
  ThroughBoardMatch,
  UpdateCheckResult,
  UpdateReport,
  WatchFolderSummary,
} from "./types";
import type { ThemeDef, ThemeList } from "./theme/types";

export const api = {
  listProfiles: () => invoke<ProfileRecord[]>("list_profiles"),
  /** Names of stored boards that cannot be read and are therefore missing from the list. */
  listUnreadableBoards: () => invoke<string[]>("list_unreadable_boards"),
  saveProfile: (profile: BoardProfile) =>
    invoke<ProfileRecord>("save_profile", { profile }),
  deleteProfile: (id: string) => invoke<void>("delete_profile", { id }),
  uploadGoldenFromPath: (profileId: string, side: BoardSide, filePath: string) =>
    invoke<GoldenPreviewPayload>("upload_golden_from_path", {
      profileId,
      side,
      filePath,
    }),
  getGoldenPreview: (profileId: string, side: BoardSide) =>
    invoke<GoldenPreviewPayload>("get_golden_preview", { profileId, side }),
  runInspectionFromPath: (
    profileId: string,
    side: BoardSide,
    mode: AlignmentMode,
    filePath: string,
    /** The user was warned this capture is a poor match for the reference and chose to proceed. */
    allowPoorMatch = false
  ) =>
    invoke<InspectionPayload>("run_inspection_from_path", {
      profileId,
      side,
      mode,
      filePath,
      allowPoorMatch,
    }),
  runManualAlignment: (
    /** `InspectionPayload.inspection_id` of the result the corners were marked on. */
    inspectionId: string,
    profileId: string,
    side: BoardSide,
    /** On `uut_raw_fov_rgb_url`, the capture as taken. */
    uutPtsNorm: [number, number][],
    goldPtsNorm: [number, number][]
  ) =>
    invoke<InspectionPayload>("run_manual_alignment", {
      inspectionId,
      profileId,
      side,
      uutPtsNorm,
      goldPtsNorm,
    }),
  correlateSides: (frontReport: AnalysisReport, backReport: AnalysisReport) =>
    invoke<ThroughBoardMatch[]>("correlate_sides", {
      frontReport,
      backReport,
    }),
  /** Writes into a new subfolder of `outDir`; returns the path of `report.html`. */
  exportHtmlReport: (inspectionId: string, profileId: string, side: BoardSide, outDir: string) =>
    invoke<string>("export_html_report", { inspectionId, profileId, side, outDir }),
  exportProfileBundle: (profileId: string, outPath: string) =>
    invoke<string>("export_profile_bundle", { profileId, outPath }),
  /** Reads a `.cbprofile` without changing anything. */
  previewProfileBundle: (bundlePath: string) =>
    invoke<BundlePreview>("preview_profile_bundle", { bundlePath }),
  importProfileBundle: (bundlePath: string, policy: ImportPolicy) =>
    invoke<ProfileRecord>("import_profile_bundle", { bundlePath, policy }),
  scoreLiveFrameB64: (
    profileId: string,
    side: BoardSide,
    mode: AlignmentMode,
    jpegB64: string
  ) =>
    invoke<LiveAlignmentScore>("score_live_frame_b64", {
      profileId,
      side,
      mode,
      jpegB64,
    }),
  startWatchFolder: (folderPath: string) =>
    invoke<WatchFolderSummary>("start_watch_folder", { folderPath }),
  stopWatchFolder: () => invoke<void>("stop_watch_folder"),
  listInspections: (profileId: string) =>
    invoke<InspectionRecord[]>("list_inspections", { profileId }),
  listThemes: () => invoke<ThemeList>("list_themes"),
  installTheme: (filePath: string) =>
    invoke<ThemeDef>("install_theme", { filePath }),
  removeTheme: (id: string) => invoke<void>("remove_theme", { id }),
  exportTheme: (theme: ThemeDef, outPath: string) =>
    invoke<string>("export_theme", { theme, outPath }),
  openManual: (locale: string) => invoke<string>("open_manual", { locale }),
  appVersion: () => invoke<string>("app_version"),
  checkForUpdates: () => invoke<UpdateCheckResult>("check_for_updates"),
  listReleases: () => invoke<ReleaseEntry[]>("list_releases"),
  openReleaseUrl: (url: string) => invoke<void>("open_release_url", { url }),
  downloadUpdate: (version: string) => invoke<void>("download_update", { version }),
  cancelUpdate: () => invoke<void>("cancel_update"),
  /** Closes the app if it succeeds; `resume` comes back from `takeUpdateReport` after the restart. */
  applyUpdate: (resume: unknown) => invoke<void>("apply_update", { resume }),
  takeUpdateReport: () => invoke<UpdateReport | null>("take_update_report"),
  saveSnapshotB64: (dataUrlB64: string, outPath: string) =>
    invoke<string>("save_snapshot_b64", { dataUrlB64, outPath }),
  listFlirCameras: () => invoke<CameraDeviceInfo[]>("list_flir_cameras"),
  listFlirCameraCaptures: (deviceId: string, limit?: number) =>
    invoke<CameraCaptureList>("list_flir_camera_captures", {
      deviceId,
      limit: limit ?? null,
    }),
  importFlirCameraCapture: (
    deviceId: string,
    objectId: string,
    fileName: string,
    saveToPath?: string,
    /** The listed file, so another one under the same object ID is refused. */
    listed?: Pick<CameraCaptureItem, "folder_path" | "size_bytes" | "modified_epoch_ms">
  ) =>
    invoke<ImportedCameraCapture>("import_flir_camera_capture", {
      deviceId,
      objectId,
      fileName,
      saveToPath: saveToPath ?? null,
      folderPath: listed?.folder_path ?? null,
      sizeBytes: listed?.size_bytes ?? null,
      modifiedEpochMs: listed?.modified_epoch_ms ?? null,
    }),
  triggerFlirCameraCapture: (deviceId: string) =>
    invoke<void>("trigger_flir_camera_capture", { deviceId }),
  startCameraWatch: (deviceId: string) =>
    invoke<void>("start_camera_watch", { deviceId }),
  stopCameraWatch: () => invoke<void>("stop_camera_watch"),
  captureCalibratedUvc: (
    framesB64: string[],
    tMinC: number,
    tMaxC: number,
    maskHud: boolean,
    stem: string,
    saveToPath?: string
  ) =>
    invoke<ImportedCameraCapture>("capture_calibrated_uvc", {
      framesB64,
      tMinC,
      tMaxC,
      maskHud,
      stem,
      saveToPath: saveToPath ?? null,
    }),

  pickJpegFile: async (title: string): Promise<string | null> => {
    const res = await open({
      title,
      multiple: false,
      filters: [{ name: "FLIR Thermal Capture", extensions: ["jpg", "jpeg", "fff"] }],
    });
    return typeof res === "string" ? res : null;
  },
  pickDirectory: async (title: string): Promise<string | null> => {
    const res = await open({ title, directory: true, multiple: false });
    return typeof res === "string" ? res : null;
  },
  pickSaveBundle: async (
    defaultName: string,
    title = "Export Board Profile Bundle"
  ): Promise<string | null> => {
    return save({
      title,
      defaultPath: `${defaultName}.cbprofile`,
      filters: [{ name: "CB Profile Bundle", extensions: ["cbprofile"] }],
    });
  },
  pickOpenBundle: async (
    title = "Import Board Profile Bundle"
  ): Promise<string | null> => {
    const res = await open({
      title,
      multiple: false,
      filters: [{ name: "CB Profile Bundle", extensions: ["cbprofile"] }],
    });
    return typeof res === "string" ? res : null;
  },
  pickThemeFile: async (title: string): Promise<string | null> => {
    const res = await open({
      title,
      multiple: false,
      filters: [{ name: "CB Theme", extensions: ["cbtheme"] }],
    });
    return typeof res === "string" ? res : null;
  },
  pickSaveTheme: async (
    defaultName: string,
    title = "Export theme"
  ): Promise<string | null> => {
    return save({
      title,
      defaultPath: `${defaultName}.cbtheme`,
      filters: [{ name: "CB Theme", extensions: ["cbtheme"] }],
    });
  },
  pickSaveSnapshot: async (
    defaultName: string,
    title = "Save snapshot"
  ): Promise<string | null> => {
    return save({
      title,
      defaultPath: `${defaultName}.png`,
      filters: [
        { name: "PNG Image", extensions: ["png"] },
        { name: "JPEG Image", extensions: ["jpg", "jpeg"] },
      ],
    });
  },
  pickSaveRadiometricJpg: async (
    defaultName: string,
    title = "Save radiometric FLIR JPEG"
  ): Promise<string | null> => {
    const clean = defaultName.replace(/\.(jpe?g|fff)$/i, "");
    return save({
      title,
      defaultPath: `${clean || "FLIR"}.jpg`,
      filters: [{ name: "FLIR Radiometric JPEG", extensions: ["jpg", "jpeg"] }],
    });
  },
  pickSaveCalibratedFff: async (
    defaultName: string,
    title = "Save calibrated FLIR .fff"
  ): Promise<string | null> => {
    const clean = defaultName.replace(/\.(jpe?g|fff)$/i, "");
    return save({
      title,
      defaultPath: `${clean || "uvc-capture"}.fff`,
      filters: [{ name: "FLIR Radiometric Frame", extensions: ["fff"] }],
    });
  },
};

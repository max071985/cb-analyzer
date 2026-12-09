import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AlignmentMode,
  AnalysisReport,
  BoardProfile,
  BoardSide,
  GoldenPreviewPayload,
  InspectionPayload,
  InspectionRecord,
  LiveAlignmentScore,
  ProfileRecord,
  ThroughBoardMatch,
  UpdateCheckResult,
} from "./types";
import type { ThemeDef, ThemeList } from "./theme/types";

export const api = {
  listProfiles: () => invoke<ProfileRecord[]>("list_profiles"),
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
    filePath: string
  ) =>
    invoke<InspectionPayload>("run_inspection_from_path", {
      profileId,
      side,
      mode,
      filePath,
    }),
  runManualAlignment: (
    profileId: string,
    side: BoardSide,
    uutPtsNorm: [number, number][],
    goldPtsNorm: [number, number][]
  ) =>
    invoke<InspectionPayload>("run_manual_alignment", {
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
  exportHtmlReport: (profileId: string, side: BoardSide, outDir: string) =>
    invoke<string>("export_html_report", { profileId, side, outDir }),
  exportProfileBundle: (profileId: string, outPath: string) =>
    invoke<string>("export_profile_bundle", { profileId, outPath }),
  importProfileBundle: (bundlePath: string) =>
    invoke<ProfileRecord>("import_profile_bundle", { bundlePath }),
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
    invoke<void>("start_watch_folder", { folderPath }),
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
  openReleaseUrl: (url: string) => invoke<void>("open_release_url", { url }),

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
};

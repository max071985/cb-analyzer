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
} from "./types";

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
    uutPtsNorm: [number, number][],
    goldPtsNorm: [number, number][]
  ) =>
    invoke<InspectionPayload>("run_manual_alignment", {
      uutPtsNorm,
      goldPtsNorm,
    }),
  correlateSides: (frontReport: AnalysisReport, backReport: AnalysisReport) =>
    invoke<ThroughBoardMatch[]>("correlate_sides", {
      frontReport,
      backReport,
    }),
  exportHtmlReport: (outDir: string) =>
    invoke<string>("export_html_report", { outDir }),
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

  pickJpegFile: async (title: string): Promise<string | null> => {
    const res = await open({
      title,
      multiple: false,
      filters: [{ name: "FLIR R-JPEG", extensions: ["jpg", "jpeg"] }],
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
};

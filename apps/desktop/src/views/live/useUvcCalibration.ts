import { useCallback, useState } from "react";
import { api } from "../../api";
import type { UvcScale } from "../../captureMethods";
import { captureVideoBurstB64, safeFileStem } from "../../snapshot";
import type { ImportedCameraCapture } from "../../types";
import { useToast } from "../../ui";
import { useStrings } from "../../useStrings";
import { captureClipping, scalePixels } from "./clipping";
import { strings } from "./strings";

const PREF_TMIN = "cb-uvc-tmin";
const PREF_TMAX = "cb-uvc-tmax";
const PREF_MASK_HUD = "cb-uvc-mask-hud";
/** Above this percentage of the picture the warning names the share; below it, "a small area". */
const CLIP_WARN_PCT = 2;

function readNum(key: string, fallback: number): number {
  try {
    const raw = localStorage.getItem(key);
    if (raw === null) return fallback;
    const n = Number(raw);
    return Number.isFinite(n) ? n : fallback;
  } catch {
    return fallback;
  }
}

function readBool(key: string, fallback: boolean): boolean {
  try {
    const raw = localStorage.getItem(key);
    if (raw === null) return fallback;
    return raw === "1";
  } catch {
    return fallback;
  }
}

function writePref(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // storage unavailable
  }
}

export function useUvcCalibration() {
  const s = useStrings(strings);
  const toast = useToast();

  const [tMin, setTMinState] = useState(() => readNum(PREF_TMIN, 20));
  const [tMax, setTMaxState] = useState(() => readNum(PREF_TMAX, 85));
  const [maskHud, setMaskHudState] = useState(() => readBool(PREF_MASK_HUD, true));
  const [capturing, setCapturing] = useState(false);

  const setTMin = useCallback((n: number) => {
    setTMinState(n);
    writePref(PREF_TMIN, String(n));
  }, []);

  const setTMax = useCallback((n: number) => {
    setTMaxState(n);
    writePref(PREF_TMAX, String(n));
  }, []);

  const setMaskHud = useCallback((on: boolean) => {
    setMaskHudState(on);
    writePref(PREF_MASK_HUD, on ? "1" : "0");
  }, []);

  const validRange = Number.isFinite(tMin) && Number.isFinite(tMax) && tMax >= tMin + 0.5;

  /** After a capture: say which end of the scale clipped and what to change. */
  const warnClipping = useCallback(
    (res: ImportedCameraCapture) => {
      const found = captureClipping(
        res.clipped_high_pct ?? 0,
        res.clipped_low_pct ?? 0,
        scalePixels(res.thermal_width, res.thermal_height, maskHud),
        CLIP_WARN_PCT,
      );
      for (const c of found) {
        const pct = Math.round(c.pct);
        const message =
          c.end === "high"
            ? c.small
              ? s.uvcSpotHigh(tMax)
              : s.uvcClippedHigh(pct, tMax)
            : c.small
              ? s.uvcSpotLow(tMin)
              : s.uvcClippedLow(pct, tMin);
        toast.show({ tone: "error", message });
      }
    },
    [toast, s, tMin, tMax, maskHud],
  );

  const captureAndImport = useCallback(
    async (
      video: HTMLVideoElement | null,
      stemBase: string,
      onImport: (localPath: string, scale: UvcScale) => void | Promise<void>,
    ) => {
      if (!video || capturing) return;
      if (!validRange) {
        toast.show({ tone: "error", message: s.uvcRangeInvalid });
        return;
      }
      setCapturing(true);
      try {
        const frames = await captureVideoBurstB64(video, 10, 115);
        const res = await api.captureCalibratedUvc(
          frames,
          tMin,
          tMax,
          maskHud,
          safeFileStem(stemBase, "uvc"),
        );
        toast.show({ tone: "ok", message: s.uvcCalOk(res.file_name) });
        warnClipping(res);
        await onImport(res.local_path, { tMin, tMax });
      } catch (e) {
        const why = e instanceof Error ? e.message : String(e);
        toast.show({ tone: "error", message: s.uvcCalFailed(why) });
      } finally {
        setCapturing(false);
      }
    },
    [capturing, validRange, tMin, tMax, maskHud, toast, s, warnClipping],
  );

  const captureAndSave = useCallback(
    async (video: HTMLVideoElement | null, stemBase: string) => {
      if (!video || capturing) return;
      if (!validRange) {
        toast.show({ tone: "error", message: s.uvcRangeInvalid });
        return;
      }
      setCapturing(true);
      try {
        const stem = safeFileStem(stemBase, "uvc");
        const outPath = await api.pickSaveCalibratedFff(stem, s.saveUvcFff);
        if (!outPath) return;
        const frames = await captureVideoBurstB64(video, 10, 115);
        const res = await api.captureCalibratedUvc(frames, tMin, tMax, maskHud, stem, outPath);
        toast.show({ tone: "ok", message: s.uvcCalSaved(res.local_path) });
        warnClipping(res);
      } catch (e) {
        const why = e instanceof Error ? e.message : String(e);
        toast.show({ tone: "error", message: s.uvcCalFailed(why) });
      } finally {
        setCapturing(false);
      }
    },
    [capturing, validRange, tMin, tMax, maskHud, toast, s, warnClipping],
  );

  return {
    tMin,
    setTMin,
    tMax,
    setTMax,
    maskHud,
    setMaskHud,
    validRange,
    capturing,
    captureAndImport,
    captureAndSave,
  };
}

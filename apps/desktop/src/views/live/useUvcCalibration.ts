import { useCallback, useState } from "react";
import { api } from "../../api";
import { captureVideoBurstB64, safeFileStem } from "../../snapshot";
import { useToast } from "../../ui";
import { useStrings } from "../../useStrings";
import { strings } from "./strings";

const PREF_TMIN = "cb-uvc-tmin";
const PREF_TMAX = "cb-uvc-tmax";
const PREF_MASK_HUD = "cb-uvc-mask-hud";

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

  const captureAndImport = useCallback(
    async (
      video: HTMLVideoElement | null,
      stemBase: string,
      onImport: (localPath: string) => void | Promise<void>,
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
        await onImport(res.local_path);
      } catch (e) {
        const why = e instanceof Error ? e.message : String(e);
        toast.show({ tone: "error", message: s.uvcCalFailed(why) });
      } finally {
        setCapturing(false);
      }
    },
    [capturing, validRange, tMin, tMax, maskHud, toast, s],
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
      } catch (e) {
        const why = e instanceof Error ? e.message : String(e);
        toast.show({ tone: "error", message: s.uvcCalFailed(why) });
      } finally {
        setCapturing(false);
      }
    },
    [capturing, validRange, tMin, tMax, maskHud, toast, s],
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

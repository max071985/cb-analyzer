import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../api";
import { useI18n } from "../../i18n";
import { cameraWatch, useCameraWatch, type CaptureTarget } from "../../state/cameraWatch";
import type { CameraCaptureItem, CameraDeviceInfo } from "../../types";
import { useToast } from "../../ui";
import { useStrings } from "../../useStrings";
import { CaptureLister, formatTaken, importFresh, isListChanged, isPickedGone, pickDevice, type Listing } from "./cameraFiles";
import { strings } from "./strings";
import type { WatchHandle } from "./watchStore";

/** "auto": the camera's shutter; "manual": a button here. */
export type ImportOrigin = "auto" | "manual";

export interface UseFlirStorageOptions {
  autoImportDefault?: boolean;
  /** Where a capture belongs, asked when its import begins. */
  getTarget?: () => CaptureTarget | null;
  /** Called even if the view closed while the import ran. */
  onImported?: (localPath: string, target: CaptureTarget | null, origin: ImportOrigin) => void | Promise<void>;
}

export function useFlirStorage({ autoImportDefault = true, getTarget, onImported }: UseFlirStorageOptions) {
  const s = useStrings(strings);
  const { locale } = useI18n();
  const toast = useToast();
  const watch = useCameraWatch();

  const [cameras, setCameras] = useState<CameraDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState("");
  const [checking, setChecking] = useState(true);
  const [listing, setListing] = useState<Listing | null>(null);
  /** The file the user chose in the list; without one the newest is meant. */
  const [picked, setPicked] = useState<CameraCaptureItem | null>(null);
  const [importing, setImporting] = useState(false);
  const [triggering, setTriggering] = useState(false);

  const mounted = useRef(false);
  const busy = useRef(false);
  const deviceRef = useRef("");
  const [lister] = useState(() => new CaptureLister(api));
  const onImportedRef = useRef(onImported);
  onImportedRef.current = onImported;
  const getTargetRef = useRef(getTarget);
  getTargetRef.current = getTarget;
  const sRef = useRef(s);
  sRef.current = s;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const activeCamera = cameras.find((c) => c.device_id === deviceId) ?? null;
  const flirId = activeCamera?.is_flir ? activeCamera.device_id : null;
  const shown = listing && listing.deviceId === activeCamera?.device_id ? listing : null;
  const captures = shown?.items ?? [];
  const selectedCapture = picked ?? captures[0] ?? null;

  const showListing = useCallback((next: Listing) => {
    if (mounted.current && next.deviceId === deviceRef.current) setListing(next);
  }, []);

  const refreshCaptures = useCallback(async () => {
    const id = deviceRef.current;
    if (!id) return;
    const next = await lister.list(id);
    if (next) showListing(next);
  }, [lister, showListing]);

  const refreshCamera = useCallback(
    async (poll = false) => {
      try {
        const list = await api.listFlirCameras();
        if (!mounted.current) return;
        setCameras(list);
        const next = pickDevice(list, deviceRef.current)?.device_id ?? "";
        const changed = next !== deviceRef.current;
        if (changed) {
          deviceRef.current = next;
          setDeviceId(next);
          setListing(null);
          setPicked(null);
        }
        if (changed || !poll) await refreshCaptures();
      } catch {
        if (mounted.current) {
          setCameras([]);
          deviceRef.current = "";
          setDeviceId("");
        }
      } finally {
        if (mounted.current) setChecking(false);
      }
    },
    [refreshCaptures],
  );

  useEffect(() => {
    void refreshCamera();
    const md = navigator.mediaDevices;
    const onDeviceChange = () => {
      void refreshCamera();
    };
    md?.addEventListener?.("devicechange", onDeviceChange);
    return () => md?.removeEventListener?.("devicechange", onDeviceChange);
  }, [refreshCamera]);

  // Retry every 3s while no FLIR storage is detected so plugging in the cable is picked up automatically.
  useEffect(() => {
    if (flirId) return;
    const id = setInterval(() => {
      void refreshCamera(true);
    }, 3000);
    return () => clearInterval(id);
  }, [flirId, refreshCamera]);

  // Take part in the camera watch: captures come here while this is the topmost view.
  const handle = useRef<WatchHandle | null>(null);
  useEffect(() => {
    if (!autoImportDefault) return;
    const h = cameraWatch.register({
      importer: true,
      target: () => getTargetRef.current?.() ?? null,
      deliver: (e, target) => {
        void refreshCaptures();
        void onImportedRef.current?.(e.local_path, target, "auto");
      },
    });
    handle.current = h;
    return () => {
      handle.current = null;
      h.remove();
    };
  }, [autoImportDefault, refreshCaptures]);
  useEffect(() => {
    handle.current?.setDevice(flirId);
  }, [flirId, autoImportDefault]);

  const run = useCallback(
    async (save: boolean) => {
      // Never import by itself from a phone or a drive; saving a raw copy stays possible.
      if (!activeCamera || (!save && !activeCamera.is_flir) || busy.current) return;
      busy.current = true;
      setImporting(true);
      const target = getTargetRef.current?.() ?? null;
      try {
        const out = await importFresh(
          api,
          activeCamera.device_id,
          picked,
          showListing,
          save
            ? (item) => api.pickSaveRadiometricJpg(item.file_name, sRef.current.saveRadiometricJpg)
            : undefined,
        );
        if (!out) return;
        if (out.kind === "gone") {
          if (mounted.current) setPicked(null);
          toast.show({ tone: "error", message: sRef.current.pickedGone(out.name) });
        } else if (out.kind === "unlisted") {
          toast.show({ tone: "error", message: sRef.current.pickedUnlisted(out.name) });
        } else if (out.kind === "empty") {
          toast.show({ tone: "error", message: sRef.current.noCameraCaptures });
        } else if (save) {
          toast.show({ tone: "ok", message: sRef.current.savedRadiometricOk(out.res.local_path) });
        } else {
          if (mounted.current) setPicked(null);
          toast.show({ tone: "ok", message: sRef.current.importedCaptureOk(formatTaken(out.item, locale)) });
          await onImportedRef.current?.(out.res.local_path, target, "manual");
        }
      } catch (e) {
        const why = e instanceof Error ? e.message : String(e);
        const message = isListChanged(why) ? sRef.current.listChanged : sRef.current.importCaptureFailed(why);
        toast.show({ tone: "error", message });
        void refreshCamera();
      } finally {
        busy.current = false;
        if (mounted.current) setImporting(false);
      }
    },
    [activeCamera, picked, locale, showListing, refreshCamera, toast],
  );

  const importSelected = useCallback(() => run(false), [run]);
  const saveSelectedRaw = useCallback(() => run(true), [run]);

  const select = useCallback(
    (objectId: string) => {
      setPicked(captures.find((c) => c.object_id === objectId) ?? null);
    },
    [captures],
  );

  const triggerShutter = useCallback(async () => {
    if (!activeCamera || !activeCamera.supports_remote_capture || triggering) return;
    setTriggering(true);
    try {
      await api.triggerFlirCameraCapture(activeCamera.device_id);
      await refreshCaptures();
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: sRef.current.triggerShutterFailed(why) });
    } finally {
      if (mounted.current) setTriggering(false);
    }
  }, [activeCamera, triggering, refreshCaptures, toast]);

  return {
    activeCamera,
    checking,
    captures,
    truncated: shown?.truncated ?? false,
    listError: shown?.error ?? null,
    selectedCapture,
    /** True when the user chose the file; `pickedMissing` when a newer listing shows it is gone. */
    isPicked: !!picked,
    pickedMissing: isPickedGone(shown, picked),
    /** The picked file is not in the list shown, so the list needs its own entry for it. */
    pickedOutside: !!picked && !captures.some((c) => c.object_id === picked.object_id),
    select,
    /** Nothing is auto-imported from a device that is not a FLIR camera. */
    autoImport: watch.enabled && autoImportDefault && !!activeCamera?.is_flir,
    setAutoImport: cameraWatch.setEnabled,
    watchError: autoImportDefault && activeCamera?.is_flir ? watch.error : null,
    importing,
    triggering,
    refreshCamera: () => refreshCamera(),
    retryListing: refreshCaptures,
    importSelected,
    saveSelectedRaw,
    triggerShutter,
  };
}

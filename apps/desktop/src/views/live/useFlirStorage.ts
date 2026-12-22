import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../api";
import type { CameraCaptureEvent, CameraCaptureItem, CameraDeviceInfo } from "../../types";
import { useToast } from "../../ui";
import { useStrings } from "../../useStrings";
import { strings } from "./strings";

export interface UseFlirStorageOptions {
  autoImportDefault?: boolean;
  onImported?: (localPath: string, fileName: string) => void | Promise<void>;
}

export function useFlirStorage({ autoImportDefault = true, onImported }: UseFlirStorageOptions) {
  const s = useStrings(strings);
  const toast = useToast();

  const [cameras, setCameras] = useState<CameraDeviceInfo[]>([]);
  const [selectedDeviceId, setSelectedDeviceId] = useState("");
  const [checking, setChecking] = useState(true);
  const [captures, setCaptures] = useState<CameraCaptureItem[]>([]);
  const [selectedObjectId, setSelectedObjectId] = useState("");
  const [autoImport, setAutoImport] = useState(autoImportDefault);
  const [importing, setImporting] = useState(false);
  const [triggering, setTriggering] = useState(false);

  const mounted = useRef(false);
  const onImportedRef = useRef(onImported);
  onImportedRef.current = onImported;
  const sRef = useRef(s);
  sRef.current = s;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const activeCamera =
    cameras.find((c) => c.device_id === selectedDeviceId) ?? cameras.find((c) => c.is_flir) ?? cameras[0] ?? null;

  const refreshCaptures = useCallback(async (deviceId: string) => {
    if (!deviceId) {
      if (mounted.current) {
        setCaptures([]);
        setSelectedObjectId("");
      }
      return;
    }
    try {
      const { items } = await api.listFlirCameraCaptures(deviceId, 24);
      if (!mounted.current) return;
      setCaptures(items);
      setSelectedObjectId((prev) =>
        items.some((i) => i.object_id === prev) ? prev : (items[0]?.object_id ?? ""),
      );
    } catch {
      if (mounted.current) setCaptures([]);
    }
  }, []);

  const refreshCamera = useCallback(async () => {
    try {
      const list = await api.listFlirCameras();
      if (!mounted.current) return;
      setCameras(list);
      const preferred = list.find((c) => c.is_flir) ?? list[0] ?? null;
      setSelectedDeviceId((prev) =>
        prev && list.some((c) => c.device_id === prev) ? prev : (preferred?.device_id ?? ""),
      );
      if (preferred) {
        await refreshCaptures(preferred.device_id);
      } else {
        setCaptures([]);
        setSelectedObjectId("");
      }
    } catch {
      if (mounted.current) {
        setCameras([]);
        setCaptures([]);
      }
    } finally {
      if (mounted.current) setChecking(false);
    }
  }, [refreshCaptures]);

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
    if (activeCamera) return;
    const id = setInterval(() => {
      void refreshCamera();
    }, 3000);
    return () => clearInterval(id);
  }, [activeCamera, refreshCamera]);

  // Watch connected camera for new shutter captures when autoImport is enabled.
  useEffect(() => {
    const devId = activeCamera?.device_id;
    if (!devId || !autoImport) {
      void api.stopCameraWatch().catch(() => {});
      return;
    }
    let cancelled = false;
    api.startCameraWatch(devId).catch(() => {});

    const unlistenPromise = listen<CameraCaptureEvent>("flir-camera-capture", (ev) => {
      if (cancelled || !mounted.current) return;
      const payload = ev.payload;
      if (!payload || payload.device_id !== devId) return;
      toast.show({ tone: "ok", message: sRef.current.importedCaptureOk(payload.file_name) });
      void refreshCaptures(devId);
      void onImportedRef.current?.(payload.local_path, payload.file_name);
    });

    return () => {
      cancelled = true;
      void api.stopCameraWatch().catch(() => {});
      void unlistenPromise.then((u) => u()).catch(() => {});
    };
  }, [activeCamera?.device_id, autoImport, refreshCaptures, toast]);

  const selectedCapture =
    captures.find((c) => c.object_id === selectedObjectId) ?? captures[0] ?? null;

  const importSelected = useCallback(async () => {
    if (!activeCamera || !selectedCapture || importing) return;
    setImporting(true);
    try {
      const res = await api.importFlirCameraCapture(
        activeCamera.device_id,
        selectedCapture.object_id,
        selectedCapture.file_name,
      );
      toast.show({ tone: "ok", message: sRef.current.importedCaptureOk(res.file_name) });
      await onImportedRef.current?.(res.local_path, res.file_name);
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: sRef.current.importCaptureFailed(why) });
      void refreshCamera();
    } finally {
      if (mounted.current) setImporting(false);
    }
  }, [activeCamera, selectedCapture, importing, refreshCamera, toast]);

  const saveSelectedRaw = useCallback(async () => {
    if (!activeCamera || !selectedCapture || importing) return;
    setImporting(true);
    try {
      const outPath = await api.pickSaveRadiometricJpg(
        selectedCapture.file_name,
        sRef.current.saveRadiometricJpg,
      );
      if (!outPath) return;
      const res = await api.importFlirCameraCapture(
        activeCamera.device_id,
        selectedCapture.object_id,
        selectedCapture.file_name,
        outPath,
      );
      toast.show({ tone: "ok", message: sRef.current.savedRadiometricOk(res.local_path) });
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      toast.show({ tone: "error", message: sRef.current.importCaptureFailed(why) });
      void refreshCamera();
    } finally {
      if (mounted.current) setImporting(false);
    }
  }, [activeCamera, selectedCapture, importing, refreshCamera, toast]);

  const triggerShutter = useCallback(async () => {
    if (!activeCamera || !activeCamera.supports_remote_capture || triggering) return;
    setTriggering(true);
    try {
      await api.triggerFlirCameraCapture(activeCamera.device_id);
      await refreshCaptures(activeCamera.device_id);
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
    selectedCapture,
    selectedObjectId,
    setSelectedObjectId,
    autoImport,
    setAutoImport,
    importing,
    triggering,
    refreshCamera,
    importSelected,
    saveSelectedRaw,
    triggerShutter,
  };
}

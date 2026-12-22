import { describe, expect, it, vi } from "vitest";
import type { CameraCaptureEvent, CameraDeviceInfo, CameraWatchErrorEvent } from "../../types";
import { CameraWatchStore, type WatchConsumer } from "./watchStore";

const flir = (device_id: string): CameraDeviceInfo => ({
  device_id,
  friendly_name: "FLIR C5",
  manufacturer: "FLIR",
  description: "",
  is_flir: true,
  supports_remote_capture: false,
});

function setup() {
  const log: string[] = [];
  const starts: { id: string; ok: () => void; fail: (e: string) => void }[] = [];
  let emit!: (e: CameraCaptureEvent) => void;
  let emitError!: (e: CameraWatchErrorEvent) => void;
  const store = new CameraWatchStore({
    start: (id) =>
      new Promise<void>((ok, fail) => {
        log.push(`start ${id}`);
        starts.push({ id, ok: () => ok(), fail });
      }),
    stop: async () => {
      log.push("stop");
    },
    listCameras: async () => [flir("A2")],
    listen: async (c, e) => {
      emit = c;
      emitError = e;
    },
  });
  const notices = {
    imported: vi.fn(),
    startFailed: vi.fn(),
    importFailed: vi.fn(),
    ended: vi.fn(),
    unclaimed: vi.fn(),
  };
  store.notices = notices;
  const tick = () => new Promise((r) => setTimeout(r, 0));
  const view = (importer = true, side: "front" | "back" = "front") => {
    const c: WatchConsumer & { got: string[] } = {
      importer,
      got: [],
      target: () => ({ boardId: "b", side }),
      deliver: (e, t) => c.got.push(`${e.file_name}:${t?.side}`),
    };
    const handle = store.register(c);
    return { ...handle, got: c.got };
  };
  const shutter = (file_name: string, watched = "A", device = watched) =>
    emit({
      watched_device_id: watched,
      device_id: device,
      object_id: file_name,
      file_name,
      local_path: `C:/imports/${file_name}`,
      size_bytes: 1,
      camera_model: "C5",
    });
  return { store, log, starts, notices, tick, view, shutter, error: (e: CameraWatchErrorEvent) => emitError(e) };
}

async function watching(t: ReturnType<typeof setup>) {
  const v = t.view();
  v.setDevice("A");
  await t.tick();
  t.starts[0].ok();
  await t.tick();
  return v;
}

describe("camera watch owner", () => {
  it("stops a watch whose view closed while it was starting", async () => {
    const t = setup();
    const v = t.view();
    v.setDevice("A");
    await t.tick();
    v.remove();
    t.starts[0].ok();
    await t.tick();
    expect(t.log).toEqual(["start A", "stop"]);
    expect(t.store.getState().status).toBe("off");
  });

  it("does not let a quick close and reopen stop the newer watch", async () => {
    const t = setup();
    const first = t.view();
    first.setDevice("A");
    await t.tick();
    first.remove();
    const second = t.view();
    second.setDevice("A");
    t.starts[0].ok();
    await t.tick();
    expect(t.log).toEqual(["start A"]);
    expect(t.store.getState().status).toBe("watching");
  });

  it("gives a capture to the topmost view only, and keeps the watch when it closes", async () => {
    const t = setup();
    const aim = await watching(t);
    const dialog = t.view(true, "back");
    dialog.setDevice("A");
    t.shutter("one.jpg");
    expect(dialog.got).toEqual(["one.jpg:back"]);
    expect(aim.got).toEqual([]);
    dialog.remove();
    await t.tick();
    expect(t.log).toEqual(["start A"]);
    t.shutter("two.jpg");
    expect(aim.got).toEqual(["two.jpg:front"]);
    expect(t.notices.unclaimed).not.toHaveBeenCalled();
  });

  it("imports every shutter press after the view closed because of the first", async () => {
    const t = setup();
    const v = await watching(t);
    t.shutter("one.jpg");
    v.remove();
    await t.tick();
    t.shutter("two.jpg");
    expect(t.log).toEqual(["start A"]);
    expect(t.notices.unclaimed.mock.calls).toEqual([["C:/imports/two.jpg"]]);
    expect(t.store.getState().status).toBe("watching");
    t.store.setEnabled(false);
    await t.tick();
    expect(t.log).toEqual(["start A", "stop"]);
  });

  it("stops when the view closes without a capture", async () => {
    const t = setup();
    const v = await watching(t);
    v.remove();
    await t.tick();
    expect(t.log).toEqual(["start A", "stop"]);
  });

  it("lets the editor receive without starting or keeping a watch", async () => {
    const t = setup();
    t.view(false);
    await t.tick();
    expect(t.log).toEqual([]);
  });

  it("keeps matching a camera that reconnected under another ID", async () => {
    const t = setup();
    const v = await watching(t);
    v.setDevice(null);
    v.setDevice("A2");
    await t.tick();
    t.shutter("one.jpg", "A", "A2");
    expect(v.got).toEqual(["one.jpg:front"]);
    expect(t.log).toEqual(["start A"]);
  });

  it("reports a failed start, turns the switch off and can retry", async () => {
    const t = setup();
    const v = t.view();
    v.setDevice("A");
    await t.tick();
    t.starts[0].fail("camera busy");
    await t.tick();
    expect(t.notices.startFailed).toHaveBeenCalledWith("camera busy");
    expect(t.store.getState()).toEqual({ enabled: false, status: "off", error: "camera busy" });
    t.store.setEnabled(true);
    await t.tick();
    t.starts[1].ok();
    await t.tick();
    expect(t.store.getState()).toEqual({ enabled: true, status: "watching", error: null });
  });

  it("can retry a failed start after the view has closed", async () => {
    const t = setup();
    const v = t.view();
    v.setDevice("A");
    await t.tick();
    t.starts[0].fail("camera busy");
    await t.tick();
    v.remove();
    t.store.setEnabled(true);
    await t.tick();
    expect(t.starts).toHaveLength(2);
    t.starts[1].ok();
    await t.tick();
    expect(t.store.getState().status).toBe("watching");
  });

  it("reports a capture that could not be imported and a watch that ended", async () => {
    const t = setup();
    await watching(t);
    t.error({ watched_device_id: "A", file_name: "x.jpg", message: "read error", fatal: false });
    expect(t.notices.importFailed).toHaveBeenCalledWith("x.jpg", "read error");
    expect(t.store.getState().status).toBe("watching");
    t.error({ watched_device_id: "A", file_name: null, message: "gone", fatal: true });
    expect(t.notices.ended).toHaveBeenCalledWith("gone");
    expect(t.store.getState()).toEqual({ enabled: false, status: "off", error: "gone" });
  });

  it("retries with no view open on the camera that is there now", async () => {
    const t = setup();
    const v = await watching(t);
    t.shutter("one.jpg");
    v.remove();
    await t.tick();
    t.error({ watched_device_id: "A", file_name: null, message: "gone", fatal: true });
    t.store.setEnabled(true);
    await t.tick();
    t.starts[1].ok();
    await t.tick();
    expect(t.starts[1].id).toBe("A2");
    expect(t.store.getState().status).toBe("watching");
  });
});

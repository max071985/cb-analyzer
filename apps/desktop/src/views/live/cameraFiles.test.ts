import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../api";
import type { CameraCaptureItem, CameraDeviceInfo } from "../../types";
import { CaptureLister, chooseCapture, importFresh, isListChanged, isPickedGone, pickDevice } from "./cameraFiles";

vi.mock("../../api", () => ({
  api: { listFlirCameraCaptures: vi.fn(), importFlirCameraCapture: vi.fn() },
}));

const list = vi.mocked(api.listFlirCameraCaptures);
const imp = vi.mocked(api.importFlirCameraCapture);

const item = (object_id: string, file_name = `${object_id}.jpg`): CameraCaptureItem => ({
  object_id,
  file_name,
  folder_path: "",
  size_bytes: 10,
  modified_epoch_ms: null,
});
const listing = (...items: CameraCaptureItem[]) => ({ items, truncated: false });
const device = (device_id: string, is_flir: boolean): CameraDeviceInfo => ({
  device_id,
  friendly_name: device_id,
  manufacturer: "",
  description: "",
  is_flir,
  supports_remote_capture: false,
});

beforeEach(() => {
  list.mockReset();
  imp.mockReset();
  imp.mockResolvedValue({ local_path: "C:/x.jpg", file_name: "x.jpg" } as never);
});

describe("importing from the camera", () => {
  it("imports a file taken after the list was last shown", async () => {
    list.mockResolvedValue(listing(item("new"), item("old")));
    const seen = vi.fn();
    const out = await importFresh(api, "d", null, seen);
    expect(imp.mock.calls[0].slice(0, 3)).toEqual(["d", "new", "new.jpg"]);
    expect(out).toMatchObject({ kind: "imported", item: { file_name: "new.jpg" } });
    expect(seen).toHaveBeenCalled();
  });

  it("imports exactly the picked file, not the newest", async () => {
    list.mockResolvedValue(listing(item("new"), item("old")));
    await importFresh(api, "d", item("old"), () => {});
    expect(imp.mock.calls[0].slice(0, 3)).toEqual(["d", "old", "old.jpg"]);
  });

  it("imports nothing when the picked file is gone or its ID now names another file", async () => {
    list.mockResolvedValue(listing(item("new"), item("old", "other.jpg")));
    const out = await importFresh(api, "d", item("old"), () => {});
    expect(out).toEqual({ kind: "gone", name: "old.jpg" });
    expect(imp).not.toHaveBeenCalled();
  });

  /** A camera that returns only as many files as asked for. */
  const camera = (files: CameraCaptureItem[], truncated = false) =>
    list.mockImplementation(async (_d, limit) => ({ items: files.slice(0, limit ?? files.length), truncated }));
  const many = Array.from({ length: 30 }, (_, i) => item(`f${i}`));

  it("finds a picked file that newer ones pushed past the usual limit", async () => {
    camera(many);
    const out = await importFresh(api, "d", item("f27"), () => {});
    expect(out).toMatchObject({ kind: "imported" });
    expect(imp.mock.calls[0].slice(0, 3)).toEqual(["d", "f27", "f27.jpg"]);
  });

  it("does not call a file gone when the camera could not be read in full", async () => {
    camera(many, true);
    expect(await importFresh(api, "d", item("x"), () => {})).toEqual({ kind: "unlisted", name: "x.jpg" });
  });

  it("shows a picked file as gone only when the listing can tell", () => {
    const full = (items: CameraCaptureItem[], truncated = false, error: string | null = null) => ({
      deviceId: "d",
      items,
      truncated,
      error,
    });
    expect(isPickedGone(full([item("a")]), item("b"))).toBe(true);
    expect(isPickedGone(full([], false, "busy"), item("b"))).toBe(false);
    expect(isPickedGone(full([item("a")], true), item("b"))).toBe(false);
    expect(isPickedGone(full(many.slice(0, 24)), item("f27"))).toBe(false);
  });

  it("recognises the backend's changed-list refusal", () => {
    expect(isListChanged("the camera's file list changed")).toBe(true);
    expect(isListChanged("read error")).toBe(false);
  });

  it("does not pick another file for a missing pick", () => {
    expect(chooseCapture([item("a")], item("b"))).toBeNull();
  });
});

describe("listing the camera", () => {
  it("reports a failed listing as a failure, not as an empty camera", async () => {
    list.mockRejectedValue("device busy");
    expect(await new CaptureLister(api).list("d")).toEqual({
      deviceId: "d",
      items: [],
      truncated: false,
      error: "device busy",
    });
  });

  it("drops a late answer for an earlier device", async () => {
    let late!: (v: ReturnType<typeof listing>) => void;
    list.mockImplementationOnce(() => new Promise((r) => (late = r)));
    list.mockResolvedValueOnce(listing(item("flir")));
    const lister = new CaptureLister(api);
    const first = lister.list("phone");
    const second = await lister.list("camera");
    late(listing(item("photo")));
    expect(await first).toBeNull();
    expect(second?.deviceId).toBe("camera");
  });
});

describe("choosing the device", () => {
  it("prefers a FLIR over a phone that was there first", () => {
    const both = [device("phone", false), device("cam", true)];
    expect(pickDevice(both, "phone")?.device_id).toBe("cam");
    expect(pickDevice(both, "")?.device_id).toBe("cam");
  });
  it("shows another device when there is no FLIR", () => {
    expect(pickDevice([device("phone", false)], "")?.device_id).toBe("phone");
  });
});

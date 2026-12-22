import type { api } from "../../api";
import type { CameraCaptureItem, CameraDeviceInfo, ImportedCameraCapture } from "../../types";

export const LIST_LIMIT = 24;

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** A FLIR camera before anything else plugged in over USB; `previousId` decides between equals. */
export function pickDevice(cameras: CameraDeviceInfo[], previousId: string): CameraDeviceInfo | null {
  const previous = cameras.find((c) => c.device_id === previousId);
  if (previous?.is_flir) return previous;
  return cameras.find((c) => c.is_flir) ?? previous ?? cameras[0] ?? null;
}

/**
 * The file to import from a listing (newest first). Without a pick, the newest. With one, exactly
 * that file, or null: camera object IDs are not permanent, so name and size must match too.
 */
export function chooseCapture(items: CameraCaptureItem[], picked: CameraCaptureItem | null): CameraCaptureItem | null {
  if (!picked) return items[0] ?? null;
  return (
    items.find(
      (i) => i.object_id === picked.object_id && i.file_name === picked.file_name && i.size_bytes === picked.size_bytes,
    ) ?? null
  );
}

/**
 * Whether a listing shows that the picked file is gone. A failed listing, or one that may have
 * been cut off, shows nothing of the kind.
 */
export function isPickedGone(listing: Listing | null, picked: CameraCaptureItem | null): boolean {
  if (!listing || !picked || listing.error !== null || listing.truncated || listing.items.length === LIST_LIMIT) {
    return false;
  }
  return !chooseCapture(listing.items, picked);
}

/** The backend's refusal when the file no longer is what was listed. */
export const isListChanged = (message: string) => /camera's file list changed/i.test(message);

export function formatTaken(item: CameraCaptureItem, locale: string): string {
  if (item.modified_epoch_ms === null) return item.file_name;
  const when = new Date(item.modified_epoch_ms).toLocaleString(locale, {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
  return `${item.file_name}, ${when}`;
}

export interface Listing {
  deviceId: string;
  items: CameraCaptureItem[];
  truncated: boolean;
  /** The listing failed; not the same thing as a camera with no files. */
  error: string | null;
}

/** Keeps only the answer to the latest question, so files never show under another device. */
export class CaptureLister {
  private latest = 0;

  constructor(private client: Pick<typeof api, "listFlirCameraCaptures">) {}

  /** null: a newer listing was asked for meanwhile. */
  async list(deviceId: string): Promise<Listing | null> {
    const mine = ++this.latest;
    let listing: Listing;
    try {
      const { items, truncated } = await this.client.listFlirCameraCaptures(deviceId, LIST_LIMIT);
      listing = { deviceId, items, truncated, error: null };
    } catch (e) {
      listing = { deviceId, items: [], truncated: false, error: errText(e) };
    }
    return mine === this.latest ? listing : null;
  }
}

export type FreshImport =
  | { kind: "imported"; item: CameraCaptureItem; res: ImportedCameraCapture }
  /** The picked file is no longer on the camera. */
  | { kind: "gone"; name: string }
  /** The camera holds more than could be listed, and the picked file was not in the part read. */
  | { kind: "unlisted"; name: string }
  | { kind: "empty" };

/**
 * Lists the camera again, then imports: a file taken since the last look is found, and nothing is
 * imported in place of a picked file that vanished. Errors (listing included) are thrown.
 */
export async function importFresh(
  client: Pick<typeof api, "listFlirCameraCaptures" | "importFlirCameraCapture">,
  deviceId: string,
  picked: CameraCaptureItem | null,
  onListed: (listing: Listing) => void,
  saveTo?: (item: CameraCaptureItem) => Promise<string | null>,
): Promise<FreshImport | null> {
  // A picked file may have been pushed past the usual limit by newer ones: look at everything.
  const { items, truncated } = await client.listFlirCameraCaptures(deviceId, picked ? undefined : LIST_LIMIT);
  onListed({ deviceId, items, truncated, error: null });
  const item = chooseCapture(items, picked);
  if (!item) {
    if (!picked) return { kind: "empty" };
    return { kind: truncated ? "unlisted" : "gone", name: picked.file_name };
  }
  let path: string | undefined;
  if (saveTo) {
    const chosen = await saveTo(item);
    if (!chosen) return null;
    path = chosen;
  }
  const res = await client.importFlirCameraCapture(deviceId, item.object_id, item.file_name, path, item);
  return { kind: "imported", item, res };
}

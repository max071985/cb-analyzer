import { api } from "./api";
import type { InspectionPayload } from "./types";
import type { StageShape } from "./views/boards/ZoneStage";
import type { Layer } from "./views/inspect/ResultViewer";

export function safeFileStem(raw: string, fallback: string): string {
  const clean = raw
    .replace(/[\\/:*?"<>|]+/g, "-")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  const d = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
  return `${clean || fallback}-${stamp}`;
}

export function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("Could not load preview image"));
    img.src = src;
  });
}

export function captureVideoFrameCanvas(video: HTMLVideoElement): HTMLCanvasElement | null {
  const w = video.videoWidth;
  const h = video.videoHeight;
  if (w <= 0 || h <= 0) return null;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.drawImage(video, 0, 0, w, h);
  return canvas;
}

export async function captureVideoBurstB64(
  video: HTMLVideoElement,
  count = 10,
  intervalMs = 115,
): Promise<string[]> {
  if (video.readyState < 2 || video.videoWidth <= 0 || video.videoHeight <= 0) {
    throw new Error("Camera stream is not ready.");
  }
  const w = video.videoWidth;
  const h = video.videoHeight;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Could not initialize frame buffer.");

  const frames: string[] = [];
  for (let i = 0; i < count; i++) {
    ctx.drawImage(video, 0, 0, w, h);
    frames.push(canvas.toDataURL("image/png"));
    if (i + 1 < count) {
      await new Promise((r) => setTimeout(r, intervalMs));
    }
  }
  return frames;
}

export async function saveCanvasSnapshot(
  canvas: HTMLCanvasElement,
  defaultName: string,
  title: string,
): Promise<string | null> {
  const outPath = await api.pickSaveSnapshot(defaultName, title);
  if (!outPath) return null;
  const isJpeg = /\.(jpe?g)$/i.test(outPath);
  const dataUrl = isJpeg ? canvas.toDataURL("image/jpeg", 0.92) : canvas.toDataURL("image/png");
  return api.saveSnapshotB64(dataUrl, outPath);
}

function cssVar(name: string, fallback: string): string {
  if (typeof document === "undefined") return fallback;
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || fallback;
}

function drawPill(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  text: string,
  bg: string,
  fg: string,
  fontPx: number,
  borderColor?: string,
) {
  ctx.save();
  ctx.font = `600 ${fontPx}px sans-serif`;
  const padX = Math.max(5, Math.round(fontPx * 0.45));
  const h = Math.round(fontPx * 1.5);
  const w = Math.ceil(ctx.measureText(text).width) + padX * 2;
  ctx.fillStyle = bg;
  ctx.fillRect(x, y, w, h);
  if (borderColor) {
    ctx.strokeStyle = borderColor;
    ctx.lineWidth = Math.max(1, fontPx * 0.08);
    ctx.strokeRect(x, y, w, h);
  }
  ctx.fillStyle = fg;
  ctx.textBaseline = "middle";
  ctx.fillText(text, x + padX, y + h / 2);
  ctx.restore();
}

export async function renderBoardPreviewSnapshot(
  imgSrc: string,
  shapes: StageShape[],
): Promise<HTMLCanvasElement> {
  const img = await loadImage(imgSrc);
  const w = img.naturalWidth || img.width;
  const h = img.naturalHeight || img.height;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d")!;
  ctx.drawImage(img, 0, 0, w, h);

  const colors = {
    roi: cssVar("--ok", "#1c7443"),
    zone: cssVar("--warn", "#8a5800"),
    mask: cssVar("--hot", "#c22d1b"),
    ink: cssVar("--photo-ink", "#ffffff"),
    shade: cssVar("--photo-shade", "rgba(0,0,0,0.65)"),
  };
  const lw = Math.max(2, Math.round(Math.min(w, h) * 0.004));
  const fontPx = Math.max(12, Math.round(Math.min(w, h) * 0.025));

  const weight = (s: StageShape) => (s.kind === "roi" ? 0 : 1);
  for (const s of [...shapes].sort((a, b) => weight(a) - weight(b))) {
    const x = s.rect.x * w;
    const y = s.rect.y * h;
    const rw = s.rect.w * w;
    const rh = s.rect.h * h;
    const col = colors[s.kind];
    ctx.save();
    ctx.globalAlpha = s.kind === "roi" ? 0.06 : 0.14;
    ctx.fillStyle = col;
    ctx.fillRect(x, y, rw, rh);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = col;
    ctx.lineWidth = lw;
    if (s.kind === "mask") ctx.setLineDash([lw * 3, lw * 2]);
    ctx.strokeRect(x, y, rw, rh);
    ctx.restore();
    drawPill(ctx, x, y, s.label, colors.shade, colors.ink, fontPx);
  }
  return canvas;
}

export async function renderInspectionPreviewSnapshot(opts: {
  payload: InspectionPayload;
  layer: Layer;
  comparePct: number;
  labels: { reference: string; capture: string };
}): Promise<HTMLCanvasElement> {
  const { payload, layer, comparePct, labels } = opts;
  const url =
    layer === "heat"
      ? payload.blend_url
      : layer === "difference"
        ? payload.delta_map_url
        : layer === "thermal" || layer === "compare"
          ? payload.uut_thermal_url
          : payload.golden_thermal_url;

  const baseImg = await loadImage(url);
  const w = baseImg.naturalWidth || baseImg.width;
  const h = baseImg.naturalHeight || baseImg.height;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d")!;
  ctx.drawImage(baseImg, 0, 0, w, h);

  const ink = cssVar("--photo-ink", "#ffffff");
  const shade = cssVar("--photo-shade", "rgba(0,0,0,0.65)");
  const hot = cssVar("--hot", "#ff6a52");
  const cold = cssVar("--cold", "#5fa8ff");
  const fontPx = Math.max(12, Math.round(Math.min(w, h) * 0.025));

  if (layer === "compare") {
    const goldImg = await loadImage(payload.golden_thermal_url);
    const splitX = Math.max(0, Math.min(w, (comparePct / 100) * w));
    ctx.save();
    ctx.beginPath();
    ctx.rect(0, 0, splitX, h);
    ctx.clip();
    ctx.drawImage(goldImg, 0, 0, w, h);
    ctx.restore();

    const lineW = Math.max(2, Math.round(w * 0.003));
    ctx.save();
    ctx.strokeStyle = shade;
    ctx.lineWidth = lineW + 2;
    ctx.beginPath();
    ctx.moveTo(splitX, 0);
    ctx.lineTo(splitX, h);
    ctx.stroke();
    ctx.strokeStyle = ink;
    ctx.lineWidth = lineW;
    ctx.beginPath();
    ctx.moveTo(splitX, 0);
    ctx.lineTo(splitX, h);
    ctx.stroke();
    ctx.restore();

    const pad = Math.max(10, Math.round(w * 0.015));
    drawPill(ctx, pad, pad, labels.reference, shade, ink, fontPx);
    ctx.save();
    ctx.font = `600 ${fontPx}px sans-serif`;
    const capW = Math.ceil(ctx.measureText(labels.capture).width) + Math.max(5, Math.round(fontPx * 0.45)) * 2;
    ctx.restore();
    drawPill(ctx, Math.max(pad, w - pad - capW), pad, labels.capture, shade, ink, fontPx);
    return canvas;
  }

  const tw = payload.thermal_width;
  const th = payload.thermal_height;
  const sx = w / Math.max(1, tw);
  const sy = h / Math.max(1, th);
  const lw = Math.max(1.5, Math.round(Math.min(w, h) * 0.003));
  const pillH = Math.round(fontPx * 1.45);

  for (const a of payload.report.anomalies) {
    const [x0, y0, x1, y1] = a.bbox_thermal;
    const bx = x0 * sx;
    const by = y0 * sy;
    const bw = (x1 - x0 + 1) * sx;
    const bh = (y1 - y0 + 1) * sy;
    const col = a.polarity === "hot" ? hot : cold;

    ctx.save();
    ctx.strokeStyle = shade;
    ctx.lineWidth = lw + 2;
    ctx.strokeRect(bx, by, bw, bh);
    ctx.strokeStyle = col;
    ctx.lineWidth = lw;
    ctx.strokeRect(bx, by, bw, bh);
    ctx.restore();

    const flip = y0 / Math.max(1, th) < 0.08;
    const ty = flip ? Math.min(h - pillH, by + bh + 2) : Math.max(0, by - pillH - 2);
    drawPill(ctx, bx, ty, String(a.id), shade, ink, fontPx, col);
  }

  return canvas;
}

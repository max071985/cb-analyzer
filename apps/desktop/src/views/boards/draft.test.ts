import { describe, expect, it } from "vitest";
import { affectsAnalysis, pixelChecked } from "../../state/results";
import { blankProfile, roiOf, setRoi, snapshot, toSave } from "./draft";

const A = { x: 0, y: 0, w: 0.5, h: 1 };
const B = { x: 0.5, y: 0, w: 0.5, h: 1 };
const start = { ...blankProfile(), name: "Board", board_roi: A };

describe("board area per side", () => {
  it("follows the front until the back has its own", () => {
    expect(roiOf(start, "back")).toEqual(A);
    const p = setRoi(start, "back", B, true);
    expect(roiOf(p, "back")).toEqual(B);
    expect(roiOf(p, "front")).toEqual(A);
  });

  it("leaves a back that is in use alone when the front changes", () => {
    const p = setRoi(start, "front", B, true);
    expect(roiOf(p, "front")).toEqual(B);
    expect(roiOf(p, "back")).toEqual(A);
  });

  it("starts an unused back from the area drawn on the front", () => {
    expect(roiOf(setRoi(start, "front", B, false), "back")).toEqual(B);
  });

  it("stores the back's area only when it differs, so opening a board does not change it", () => {
    expect(toSave(setRoi(start, "back", B, true)).board_roi_back).toEqual(B);
    const same = setRoi(start, "back", { ...A }, true);
    expect("board_roi_back" in toSave(same)).toBe(false);
    expect(snapshot(same)).toBe(snapshot(start));
    expect(snapshot({ ...start, board_roi_back: null })).toBe(snapshot(start));
  });

  it("makes results out of date only when an area really changes", () => {
    expect(affectsAnalysis(start, setRoi(start, "back", { ...A }, true))).toBe(false);
    expect(affectsAnalysis(start, setRoi(start, "back", B, true))).toBe(true);
  });

  it("marks what was checked by the side's own area", () => {
    const p = setRoi(start, "back", B, true);
    const checked = (side: "front" | "back") => pixelChecked(1, 5, 10, 10, 30, 30, p, side);
    expect(checked("front")).toBe(true);
    expect(checked("back")).toBe(false);
  });
});

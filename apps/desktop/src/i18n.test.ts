import { describe, expect, it } from "vitest";
import { formatAnomalyHints, formatGuidance, formatManualError } from "./i18n";
import type { ThermalAnomaly } from "./types";
import { strings } from "./views/live/strings";

const cyrillic = /[А-Яа-я]/;

describe("texts from the Rust side in Russian", () => {
  // The lines as `cb_core::align` writes them.
  it.each([
    "Alignment locked",
    "Poor match with the reference: compared anyway at the user's request",
    "The photos did not match: the board and side could not be confirmed (compared by temperature only)",
    "Thermal alignment did not settle: move the board closer to its reference position on the stand",
    "Fixed-stand thermal alignment applied",
    "Manual 4-point alignment applied",
    "Align board inside frame — searching features...",
    "Align board inside frame — low feature overlap",
    "Hold steady — estimating board pose...",
    "Shift camera left (or board right)",
    "Shift camera right (or board left)",
    "Shift camera up (or board down)",
    "Shift camera down (or board up)",
    "Move closer (~6%) to lock parallax",
    "Move farther (~6%) to lock parallax",
    "Rotate board by -3.0°",
    "Low feature lock (8 inliers; need >= 12)",
    "High reprojection error (3.10 px)",
  ])("translates %s", (line) => {
    const [ru] = formatGuidance([line], "ru");
    expect(ru).not.toBe(line);
    expect(ru).toMatch(cyrillic);
  });

  it("moves the camera and the board in opposite directions", () => {
    expect(formatGuidance(["Shift camera left (or board right)"], "ru")).toEqual(["Сдвиньте камеру влево (или плату вправо)"]);
    expect([strings.en.left, strings.ru.left]).toEqual(["Shift camera left", "Сдвиньте камеру влево"]);
  });

  it("explains refused corners", () => {
    const why =
      "Alignment failed: the corners would mirror or badly distort the capture — place the same four corners in the same order on both pictures";
    expect(formatManualError(why, "ru")).toMatch(/^С такими углами/);
    expect(formatManualError(why, "en")).toBe(why);
  });
});

describe("Russian hints of a finding", () => {
  const hot = (over: object) => ({ polarity: "hot", peak_uut_c: 90, peak_env_delta_c: 20, triage_hints: [], ...over }) as unknown as ThermalAnomaly;

  it("warns that a clipped reading may be far too low", () => {
    const hints = formatAnomalyHints(hot({ at_scale_max: true }), 0, "ru");
    expect(hints[0]).toContain("≥ 90.0°C");
    expect(hints[1]).toMatch(/верхней границе шкалы/);
    expect(formatAnomalyHints(hot({}), 0, "ru")).toHaveLength(hints.length - 1);
  });

  it("does not say a spot is above the reference when it is not", () => {
    expect(formatAnomalyHints(hot({ peak_env_delta_c: -2 }), 0, "ru")[0]).toBe("Горячая точка 90.0°C.");
  });
});

import { describe, expect, it } from "vitest";
import { formatAnomalyHints, formatGuidance, formatReason } from "./i18n";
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
    expect(formatReason(why, "ru")).toMatch(/^С такими углами/);
    expect(formatReason(why, "en")).toBe(why);
  });

  // As written by the desktop backend; the last part of some comes from the system.
  it.each([
    "This result has been replaced or the board has changed. Inspect the capture again.",
    "The reference or board settings changed during the inspection. Inspect the capture again.",
    "The folder was removed or renamed.",
    "It was replaced by another folder with the same name.",
    "It has not been reachable for 15 seconds.",
    "It could not be told whether this file is new, so it was not imported. Import it from the list if needed.",
    "The camera is not reachable. Automatic import will go on when it is connected again.",
    "Another camera is connected now. Captures already on it are not imported, only those taken from now on.",
    "The selected device is not a FLIR camera.",
    "The watch failed unexpectedly.",
    "camera device not found: usb#1",
  ])("translates %s", (line) => {
    expect(formatReason(line, "ru")).toMatch(/^[А-ЯЁ][^A-Za-z]*(FLIR)?[^A-Za-z]*$/);
  });

  it.each([
    "The download was interrupted. Check your internet connection and try again.",
    "The download is damaged. Try again.",
    "The program files were not replaced.",
    "The installation was cancelled.",
    "An update is already in progress.",
    "The setup program failed (code 2).",
    "Your data could not be backed up, so nothing was changed: 5",
    "The program folder cannot be changed: 5",
    "The program files could not be replaced: 5",
    "The update could not be started: 5",
  ])("translates the update problem %s", (line) => {
    expect(formatReason(line, "ru").replace(/GitHub|code/g, "")).toMatch(/^[А-ЯЁ][^A-Za-z]*$/);
  });

  it("keeps the system's own details", () => {
    expect(formatReason("Tried 3 times: USB error", "ru")).toBe("Три попытки не удались: USB error");
    expect(formatReason("The files on the camera cannot be read (access denied).", "ru")).toBe("Файлы на камере не читаются (access denied).");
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

  it("names the alarm, not the reference, where the reference is blank", () => {
    const [first] = formatAnomalyHints(hot({ no_reference: true, peak_gold_c: 80 }), 0, "ru");
    expect(first).toBe("Горячая точка 90.0°C: выше аварийной температуры 80.0°C. В эталоне здесь нет температур.");
  });

  it("does not say a spot is above the reference when it is not", () => {
    expect(formatAnomalyHints(hot({ peak_env_delta_c: -2 }), 0, "ru")[0]).toBe("Горячая точка 90.0°C.");
  });
});

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { alignPictures } from "../../state/results";
import type { AnalysisReport, InspectionPayload, InspectionRecord } from "../../types";
import { captureGuide } from "./guide";
import { HistoryMeta, Panel, type PanelProps } from "./Panel";
import { ErrorState } from "./StageStates";
import { strings } from "./strings";

vi.mock("../../api", () => ({ api: {} }));

const en = strings.en;
const nothing = () => {};

const anomaly = {
  id: 1,
  polarity: "hot",
  severity: "warning",
  matched_zones: [],
  triage_hints: [],
  peak_uut_c: 60,
  peak_gold_c: 40,
  peak_env_delta_c: 15,
  area_px: 9,
  at_scale_max: true,
};

function panel(report: Partial<AnalysisReport> & { passed?: boolean }, over: Partial<PanelProps> = {}) {
  const { passed = true, stats, ...rest } = report;
  const payload = {
    uut_camera_model: "",
    golden_camera_model: "",
    report: {
      anomalies: [],
      alignment: { passed, guidance: [], confidence_score: 90 },
      stats: { raw_delta_median_c: 0, global_shift_warning: null, valid_roi_pixels: 100, ...stats },
      ...rest,
    },
  } as unknown as InspectionPayload;
  const props: PanelProps = {
    payload,
    side: "front",
    through: [],
    history: [],
    selectedId: null,
    hoverId: null,
    soakSeconds: 60,
    mode: "handheld",
    warming: false,
    watching: false,
    otherSide: null,
    stale: false,
    onSelect: nothing,
    onHover: nothing,
    onJump: nothing,
    onNext: nothing,
    onAlign: nothing,
    onExport: nothing,
    onSaveSnapshot: nothing,
    onOpenCamera: nothing,
    onCalibrated: nothing,
    onWatch: nothing,
    onWarm: nothing,
    onMode: nothing,
    onInspectOther: nothing,
    ...over,
  };
  return renderToStaticMarkup(<Panel {...props} />);
}

describe("verdict panel", () => {
  it("never calls an unchecked board clear", () => {
    const html = panel({ verdict: "not_checked" });
    expect(html).toContain('data-verdict="not_checked"');
    expect(html).toContain(en.notCheckedBody);
    expect(html).not.toContain(en.noSuspects);
    // flagged like a weak result, not a plain heading
    expect(html).toMatch(/data-verdict="not_checked"><svg/);
  });

  it("limits 'nothing found' to the checked area", () => {
    const html = panel({ verdict: "clear", notices: [{ kind: "reference_gap", pct: 20 }] });
    expect(html).toContain(en.noSuspectsPartial);
    expect(html).toContain(en.noticeReferenceGap(20));
  });

  it("shows every notice", () => {
    const html = panel({
      verdict: "weak",
      passed: false,
      notices: [
        { kind: "board_not_verified" },
        { kind: "scale_clipped", max_c: 60, pixels: 12 },
        { kind: "emissivity_mismatch", golden: 0.95, uut: 0.7 },
        { kind: "reflected_temp_mismatch", golden_c: 20, uut_c: 30 },
      ],
    });
    for (const kind of ["board_not_verified", "scale_clipped", "emissivity_mismatch", "reflected_temp_mismatch"]) {
      expect(html).toContain(`data-kind="${kind}"`);
    }
    expect(html).toContain(en.noticeNotVerified);
  });

  it("reads a clipped reading as a lower bound", () => {
    const html = panel({ verdict: "suspects", anomalies: [anomaly] as never }, { selectedId: 1 });
    expect(html).toMatch(/≥ 60\.0/);
    expect(html).toMatch(/≥ \+15\.0/);
  });

  it("shows a finding over a blank reference against the alarm, not a made-up reference", () => {
    const gap = { ...anomaly, at_scale_max: false, no_reference: true, peak_uut_c: 90, peak_gold_c: 80, peak_env_delta_c: 10 };
    const html = panel({ verdict: "suspects", anomalies: [gap] as never }, { selectedId: 1 });
    expect(html).toContain(`<dt>${en.alarmLimit}</dt>`);
    expect(html).not.toContain(`<dt>${en.referencePeak}</dt>`);
    expect(html).not.toMatch(/\+10\.0/);
  });

  it("marks an out-of-date result and offers to inspect again instead of aligning", () => {
    const html = panel({ verdict: "weak", passed: false }, { stale: true, onReinspect: nothing });
    expect(html).toContain(en.staleTitle);
    expect(html).toContain(en.inspectAgain);
    expect(html).not.toContain(en.alignByHand);
  });
});

describe("recent list", () => {
  it("flags an old weak row instead of showing only its count", () => {
    const record = { report: { anomalies: [], alignment: { passed: false }, stats: {} } } as unknown as InspectionRecord;
    const html = renderToStaticMarkup(<HistoryMeta record={record} side="Front" weak={en.historyWeak} notChecked={en.historyNotChecked} />);
    // the visible mark, not just the attribute
    expect(html).toContain(`</svg>${en.historyWeak}<`);
    expect(html).toContain('data-verdict="weak"');
  });
});

describe("error screen", () => {
  const html = renderToStaticMarkup(
    <ErrorState
      kind="inspect"
      message="alignment failed: ransac"
      guide={captureGuide("alignment failed: ransac", "en", { mode: "handheld", hasPath: true })}
      onChoose={nothing}
      onRetryStand={nothing}
    />,
  );
  const button = (label: string) => html.match(new RegExp(`<button[^>]*class="([^"]*)"[^>]*>(?:(?!</button>).)*${label}`))?.[1] ?? "";

  it("makes another capture the main action, not Stand mode", () => {
    expect(button(en.chooseAnother)).toMatch(/primary/);
    expect(button(en.retryStand)).not.toMatch(/primary/);
  });
});

describe("align by hand", () => {
  it("shows the capture as taken", () => {
    const p = { uut_raw_fov_rgb_url: "raw", uut_fov_rgb_url: "warped", golden_fov_rgb_url: "ref" } as InspectionPayload;
    expect(alignPictures(p)).toEqual({ captureUrl: "raw", referenceUrl: "ref" });
  });
});

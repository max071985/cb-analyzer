import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { isCalibratedVideo } from "../../captureMethods";
import { formatAnomalyHints, formatGuidance, useI18n } from "../../i18n";
import { strings as shellStrings } from "../../state/strings";
import { Button, Icon, Menu, MenuItem, Popover } from "../../ui";
import { cx } from "../../ui/cx";
import { useStrings } from "../../useStrings";
import type { AlignmentMode, BoardSide, InspectionPayload, InspectionRecord, ThermalAnomaly, ThroughBoardMatch } from "../../types";
import { useFmt } from "./format";
import { strings } from "./strings";
import styles from "./Panel.module.css";

export interface PanelProps {
  payload: InspectionPayload;
  side: BoardSide;
  through: ThroughBoardMatch[];
  history: InspectionRecord[];
  selectedId: number | null;
  onSelect: (id: number | null) => void;
  onHover: (id: number | null) => void;
  hoverId: number | null;
  /** switch to the other side and open finding `id` there */
  onJump: (side: BoardSide, id: number) => void;
  soakSeconds: number;
  mode: AlignmentMode;
  warming: boolean;
  watching: boolean;
  otherSide: { side: BoardSide; pending: boolean } | null;
  onNext: () => void;
  onAlign: () => void;
  onExport: () => void;
  onSaveSnapshot: () => void;
  onOpenCamera: () => void;
  onCalibrated: () => void;
  onWatch: () => void;
  onWarm: () => void;
  onMode: (m: AlignmentMode) => void;
  onInspectOther: () => void;
}

const RESTATING = /^(Hotspot at|Under-heated region at|Горячая точка|Холодная зона)/;

export function Panel(p: PanelProps) {
  const s = useStrings(strings);
  const sh = useStrings(shellStrings);
  const { locale } = useI18n();
  const fmt = useFmt();
  const { report } = p.payload;
  const weak = !report.alignment.passed;
  const n = report.anomalies.length;
  const median = report.stats.raw_delta_median_c;
  const shift = report.stats.global_shift_warning;
  const coverageWarn = report.stats.roi_coverage_warning;
  const totalRoi = report.stats.total_roi_pixels ?? 0;
  const missingPct =
    coverageWarn && totalRoi > 0
      ? Math.min(100, Math.max(1, Math.round(((totalRoi - report.stats.valid_roi_pixels) / totalRoi) * 100)))
      : null;
  const guidance = formatGuidance(report.alignment.guidance, locale);
  const calCapture = isCalibratedVideo(p.payload.uut_camera_model);
  const calReference = isCalibratedVideo(p.payload.golden_camera_model);

  const listRef = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (p.selectedId === null) return;
    listRef.current?.querySelector(`[data-row="${p.selectedId}"]`)?.scrollIntoView({ block: "nearest" });
  }, [p.selectedId]);

  const alsoOn = (a: ThermalAnomaly): number | null => {
    const m = p.through.find((t) => (p.side === "front" ? t.front_anomaly_id : t.back_anomaly_id) === a.id);
    return m ? (p.side === "front" ? m.back_anomaly_id : m.front_anomaly_id) : null;
  };
  const other: BoardSide = p.side === "front" ? "back" : "front";

  return (
    <aside className={styles.panel} aria-label={s.findings}>
      <div className={styles.scroll}>
        <header className={styles.verdict}>
          <h2 className={cx(styles.headline, weak && styles.weak)} data-testid="verdict" data-verdict={weak ? "weak" : n > 0 ? "suspects" : "clear"}>
            {weak ? s.weakTitle : n > 0 ? s.suspects(n) : s.noSuspects}
          </h2>
          {weak && (
            <>
              <p className={styles.note}>{s.weakBody}</p>
              {guidance.length > 0 && (
                <ul className={styles.guidance}>
                  {guidance.map((g) => (
                    <li key={g}>{g}</li>
                  ))}
                </ul>
              )}
              <Button variant="primary" className={styles.alignBtn} onClick={p.onAlign}>
                {s.alignByHand}
              </Button>
            </>
          )}
          {!weak && n === 0 && <p className={styles.note}>{s.noSuspectsNote}</p>}
          {shift && (
            <p className={styles.note} data-testid="shift-notice">
              {median < 0 ? s.shiftCooler(fmt.temp(Math.abs(median))) : s.shiftWarmer(fmt.temp(Math.abs(median)))}
            </p>
          )}
          {missingPct !== null && (
            <p className={styles.note} data-testid="coverage-notice">
              {s.clippedBoard(missingPct)}
            </p>
          )}
          {weak && n === 0 && <p className={styles.note}>{s.weakEmpty}</p>}
          {calCapture !== calReference && (
            <div className={styles.caution} role="note" data-testid="mixed-methods">
              <Icon name="warning" size={16} />
              <div>
                <p className={styles.cautionTitle}>{s.mixedMethodsTitle}</p>
                <p className={styles.note}>{calCapture ? s.mixedMethodsCalCapture : s.mixedMethodsCalReference}</p>
              </div>
            </div>
          )}
          {p.payload.forced_stand && <p className={styles.note}>{s.forcedStand}</p>}
        </header>

        {n > 0 && (
          <ul ref={listRef} className={cx(styles.list, weak && styles.unreliable)} aria-label={s.findingsList}>
            {report.anomalies.map((a) => {
              const open = p.selectedId === a.id;
              const hints = formatAnomalyHints(a, median, locale).filter((h) => !RESTATING.test(h));
              const also = alsoOn(a);
              return (
                <li key={a.id} className={styles.item} data-open={open ? "" : undefined}>
                  <button
                    type="button"
                    className={cx(styles.row, a.severity === "critical" && styles.critical, (open || p.hoverId === a.id) && styles.hl)}
                    data-row={a.id}
                    aria-expanded={open}
                    onClick={() => p.onSelect(open ? null : a.id)}
                    onPointerEnter={() => p.onHover(a.id)}
                    onPointerLeave={() => p.onHover(null)}
                    onFocus={() => p.onHover(a.id)}
                    onBlur={() => p.onHover(null)}
                  >
                    <span className={styles.num}>{a.id}</span>
                    <span className={styles.kind} data-polarity={a.polarity}>
                      {a.polarity === "hot" ? s.hot : s.cold}
                    </span>
                    <span className={styles.zoneName}>{a.matched_zones.join(", ")}</span>
                    <span className={styles.delta}>{fmt.delta(a.peak_env_delta_c)}</span>
                    {a.severity === "critical" && <span className={styles.sr}>{s.critical}</span>}
                  </button>
                  {open && (
                    <div className={styles.detail}>
                      <dl className={styles.facts}>
                        <dt>{s.capturePeak}</dt>
                        <dd>{fmt.temp(a.peak_uut_c)}</dd>
                        <dt>{s.referencePeak}</dt>
                        <dd>{fmt.temp(a.peak_gold_c)}</dd>
                        <dt>{s.area}</dt>
                        <dd>{a.area_px} px</dd>
                      </dl>
                      {hints.length > 0 && (
                        <ul className={styles.hints}>
                          {hints.map((h) => (
                            <li key={h}>{h}</li>
                          ))}
                        </ul>
                      )}
                      {also !== null && (
                        <button type="button" className={styles.link} onClick={() => p.onJump(other, also)}>
                          {s.alsoOn(other, also)}
                        </button>
                      )}
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        <div className={styles.disclosures}>
          <Disclosure title={s.alignment} value={`${Math.round(report.alignment.confidence_score)}%`}>
            <dl className={styles.facts}>
              <dt>{s.matches}</dt>
              <dd>{s.matchesOf(report.alignment.inliers, report.alignment.raw_matches)}</dd>
              <dt>{s.error}</dt>
              <dd>{fmt.num(report.alignment.mean_reproj_err_px)} px</dd>
              <dt>{s.scale}</dt>
              <dd>{fmt.num(report.alignment.scale_factor, 3)}×</dd>
              <dt>{s.rotation}</dt>
              <dd>{fmt.num(report.alignment.rotation_deg, 1)}°</dd>
              <dt>{s.shift}</dt>
              <dd>{fmt.num(report.alignment.center_shift_px, 1)} px</dd>
            </dl>
            {!weak && guidance.length > 0 && (
              <ul className={styles.hints}>
                {guidance.map((g) => (
                  <li key={g}>{g}</li>
                ))}
              </ul>
            )}
          </Disclosure>
          {p.history.length > 0 && (
            <Disclosure title={s.recent} value={String(p.history.length)}>
              <ul className={styles.history}>
                {p.history.slice(0, 8).map((h) => (
                  <li key={h.id}>
                    <span className={styles.hFile}>{h.report.uut_source}</span>
                    <span className={styles.hMeta}>
                      {h.side === "front" ? sh.front : sh.back} · {h.report.anomalies.length}
                    </span>
                    <span className={styles.hMeta}>{fmt.date(h.created_at)}</span>
                  </li>
                ))}
              </ul>
            </Disclosure>
          )}
        </div>
      </div>

      <footer className={styles.footer}>
        {p.otherSide && !p.otherSide.pending && (
          <button type="button" className={styles.nowLink} onClick={p.onInspectOther}>
            {s.nowInspect(p.otherSide.side)}
          </button>
        )}
        <div className={styles.actions}>
          <Button variant={weak ? "secondary" : "primary"} className={styles.next} onClick={p.onNext}>
            {s.nextCapture}
          </Button>
          <Popover
            align="end"
            trigger={(t) => (
              <Button {...t} aria-haspopup="menu" aria-label={s.more} title={s.more} icon="more" className={styles.moreBtn} />
            )}
          >
            <Menu label={s.more}>
              <MenuItem icon="download" shortcut="Ctrl+E" onSelect={p.onExport}>
                {s.exportReport}
              </MenuItem>
              <MenuItem icon="camera" shortcut="Ctrl+S" onSelect={p.onSaveSnapshot}>
                {s.saveSnapshot}
              </MenuItem>
              <MenuItem icon="image" onSelect={p.onOpenCamera}>
                {s.cameraSnapshot}
              </MenuItem>
              <MenuItem icon="camera" onSelect={p.onCalibrated}>
                {s.calibratedVideo}
              </MenuItem>
              <MenuItem icon="target" onSelect={p.onAlign}>
                {s.alignByHand}
              </MenuItem>
              <div role="separator" className={styles.sep} />
              {!p.watching && (
                <MenuItem icon="folder" onSelect={p.onWatch}>
                  {s.watchFolder}
                </MenuItem>
              )}
              {!p.warming && (
                <MenuItem icon="timer" onSelect={p.onWarm}>
                  {s.warmUp(p.soakSeconds)}
                </MenuItem>
              )}
              <MenuItem icon={p.mode === "handheld" ? "check" : undefined} onSelect={() => p.onMode("handheld")}>
                {s.handheldMode}
              </MenuItem>
              <MenuItem icon={p.mode === "fixed" ? "check" : undefined} onSelect={() => p.onMode("fixed")}>
                {s.standMode}
              </MenuItem>
            </Menu>
          </Popover>
        </div>
      </footer>
    </aside>
  );
}

function Disclosure({ title, value, children }: { title: string; value: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <section className={styles.disc}>
      <button type="button" className={styles.discBtn} aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
        <span>{title}</span>
        <span className={styles.discValue}>{value}</span>
        <Icon name="chevron-down" size={16} className={cx(styles.chev, open && styles.chevOpen)} />
      </button>
      {open && (
        <div id={id} className={styles.discBody}>
          {children}
        </div>
      )}
    </section>
  );
}

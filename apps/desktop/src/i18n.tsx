import React, { createContext, useContext, useEffect, useState } from "react";
import type {
  AlignmentMode,
  AnomalyPolarity,
  BoardSide,
  Severity,
  ThermalAnomaly,
  ThroughBoardMatch,
} from "./types";

export type Locale = "en" | "ru";

const STORAGE_KEY = "cb-analyzer-locale";

const en = {
  // App & Topbar
  noProfileSelected: "No Profile Selected",
  tabInspect: "Thermal Inspection",
  tabLive: "Live UVC Alignment Coach",
  emptyWorkspace:
    "Create a Board Profile or import a .cbprofile bundle in the sidebar to start.",
  exportedBundle: "Exported profile bundle to",
  importedProfile: "Imported profile:",
  initError: "Init error:",
  dialogExportTitle: "Export Board Profile Bundle",
  dialogImportTitle: "Import Board Profile Bundle",

  // Sidebar
  subtitle: "FLIR C5 Radiometric Workbench · Offline",
  newProfile: "+ New Profile",
  editZones: "Edit & Zones",
  boardProfiles: "Board Profiles",
  noProfilesHint:
    "No profiles yet. Create a new profile or import an existing .cbprofile bundle.",
  portableBundles: "Portable Bundles (.cbprofile)",
  exportBtn: "Export",
  importBtn: "Import",

  // Sides & Modes
  front: "Front",
  back: "Back",
  fixed: "Fixed Stand",
  handheld: "Handheld",

  // Profile Editor
  createProfileTitle: "Create Board Profile",
  editProfileTitle: "Edit Profile:",
  deleteBtn: "Delete",
  saveProfileBtn: "Save Profile",
  closeBtn: "Close",
  savedProfileStatus: "Saved profile to SQLite.",
  fieldName: "Name",
  fieldRevision: "Revision",
  fieldDefaultMode: "Default Mode",
  fieldSoakTimer: "Soak Timer (s)",
  fieldHotRel: "Hot Rel ΔT (°C)",
  fieldColdRel: "Cold Rel ΔT (°C)",
  frontSide: "Front Side",
  backSide: "Back Side",
  uploadGoldenFront: "Upload Golden Front",
  uploadGoldenBack: "Upload Golden Back",
  drawToolLabel: "Draw Tool:",
  toolRoi: "Board ROI (Green)",
  toolExclusion: "Exclusion Mask (Red)",
  toolFunctional: "Functional Zone (Amber)",
  canvasEmptyPrompt: "Upload a Golden FLIR R-JPEG to draw ROI & Zones",
  boardRoiLabel: "Board ROI",
  exclPrefix: "EXCL:",
  zonesOn: "Zones on",
  maskBadge: "MASK",
  goldenLoaded: "Golden",
  loadedSuffix: "loaded",

  // Inspection View
  modeLabel: "Mode:",
  openFlirBtn: "Open FLIR R-JPEG",
  analyzingBtn: "Analyzing...",
  watchFolderBtn: "Watch Folder",
  stopWatchBtn: "Stop Watch",
  startSoak: "Start Soak",
  soakDone: "Soak Done ✓",
  soakPrefix: "Soak:",
  manual4PtBtn: "Manual 4-Pt Align",
  exportHtmlBtn: "Export HTML Report",
  noGoldenWarnPrefix: "No Golden baseline uploaded for",
  noGoldenWarnSuffix:
    "side yet. Click Edit & Zones in the sidebar to attach a Golden FLIR C5 R-JPEG.",
  throughBoardTitle: "Through-Board Front/Back Correlation",
  viewOverlay: "Anomaly Overlay",
  viewDelta: "Envelope ΔT Map",
  viewUutThermal: "UUT Thermal",
  viewGoldThermal: "Golden Thermal",
  viewSplit: "Split Compare",
  hoverDefault: "Hover over board to inspect true radiometric °C",
  hudUut: "UUT",
  hudGold: "Golden",
  hudRaw: "Raw ΔT",
  hudEnv: "Env ΔT",
  hudZone: "Zone",
  hudScale: "Scale",
  hudOob: "OOB",
  alignQualityTitle: "Alignment Quality",
  alignLockedBadge: "LOCKED",
  alignCheckBadge: "CHECK",
  inliersLabel: "Inliers",
  reprojLabel: "Reproj",
  scaleLabel: "Scale",
  irPolishLabel: "IR Polish",
  anomaliesTitle: "Suspected Anomalies",
  noAnomalies: "No thermal anomalies detected above thresholds.",
  vsGold: "vs Gold",
  areaLabel: "Area",
  zonesLabel: "Zones",
  recentInspections: "Recent Profile Inspections",
  anomaliesCountWord: "anomalies",
  emptyInspectPrompt:
    "Select a FLIR C5 radiometric JPEG (Open FLIR R-JPEG) or start Watch Folder to analyze a board.",
  autoIngestMsg: "Auto-ingesting watched capture:",
  stoppedWatchMsg: "Stopped folder watcher.",
  watchingFolderMsg: "Watching folder for new FLIR*.jpg:",
  exportedHtmlMsg: "Exported offline HTML report:",
  inspectErrorPrefix: "Inspection error:",
  manualAlignErrorPrefix: "Manual align error:",
  pickUutTitle: "Select UUT",
  pickWatchTitle: "Select FLIR C5 USB / Sync Folder to Watch",
  pickExportHtmlTitle: "Select Output Folder for HTML Report",
  pickGoldenTitle: "Select Golden",

  // Manual 4-point modal
  manualModalTitle: "Manual 4-Point Corner Alignment",
  resetPointsBtn: "Reset Points",
  apply4PtBtn: "Apply 4-Point Homography",
  cancelBtn: "Cancel",
  manualModalHint:
    "Click 4 matching board corners in order on UUT and Golden.",
  uutRgbLabel: "UUT RGB",
  goldenRgbLabel: "Golden RGB",

  // Live Coach
  noCameraOption: "No UVC Camera Detected",
  cameraPrefix: "Camera",
  startUvcBtn: "Start UVC Feed",
  stopUvcBtn: "Stop UVC",
  ghostLabel: "Ghost",
  audioChimeLabel: "Audio Chime",
  noGoldenLiveWarn:
    "Upload a Golden FLIR R-JPEG first to enable the Live Alignment Coach.",
  liveTelemetryTitle: "Live Alignment Telemetry",
  liveLockedTitle: "LOCKED — Press FLIR C5 Shutter Now",
  liveAdjustTitle: "Adjust Position",
  liveTiltLabel: "Tilt",
  liveShiftLabel: "Shift",
  livePrompt:
    "Start the FLIR C5 USB-C UVC feed to receive real-time alignment & parallax distance guidance.",
} as const;

export type I18nDict = { [K in keyof typeof en]: string };

const ru: I18nDict = {
  // App & Topbar
  noProfileSelected: "Профиль не выбран",
  tabInspect: "Тепловой анализ",
  tabLive: "Помощник наведения (UVC)",
  emptyWorkspace:
    "Создайте профиль платы или импортируйте пакет .cbprofile на боковой панели.",
  exportedBundle: "Пакет профиля сохранён:",
  importedProfile: "Импортирован профиль:",
  initError: "Ошибка инициализации:",
  dialogExportTitle: "Экспорт пакета профиля платы",
  dialogImportTitle: "Импорт пакета профиля платы",

  // Sidebar
  subtitle: "Радиометрическая станция FLIR C5 · Офлайн",
  newProfile: "+ Новый профиль",
  editZones: "Правка и зоны",
  boardProfiles: "Профили плат",
  noProfilesHint:
    "Профилей пока нет. Создайте новый профиль или импортируйте пакет .cbprofile.",
  portableBundles: "Переносимые пакеты (.cbprofile)",
  exportBtn: "Экспорт",
  importBtn: "Импорт",

  // Sides & Modes
  front: "Лицевая",
  back: "Обратная",
  fixed: "Штатив",
  handheld: "С рук",

  // Profile Editor
  createProfileTitle: "Создать профиль платы",
  editProfileTitle: "Редактировать профиль:",
  deleteBtn: "Удалить",
  saveProfileBtn: "Сохранить",
  closeBtn: "Закрыть",
  savedProfileStatus: "Профиль сохранён в SQLite.",
  fieldName: "Название",
  fieldRevision: "Ревизия",
  fieldDefaultMode: "Режим по умолчанию",
  fieldSoakTimer: "Прогрев (сек)",
  fieldHotRel: "Порог перегрева ΔT (°C)",
  fieldColdRel: "Порог недогрева ΔT (°C)",
  frontSide: "Лицевая сторона",
  backSide: "Обратная сторона",
  uploadGoldenFront: "Загрузить эталон (Лиц.)",
  uploadGoldenBack: "Загрузить эталон (Обр.)",
  drawToolLabel: "Инструмент:",
  toolRoi: "Область платы (Зелёная)",
  toolExclusion: "Маска исключения (Красная)",
  toolFunctional: "Функц. зона (Янтарная)",
  canvasEmptyPrompt: "Загрузите эталонный FLIR R-JPEG для разметки зон",
  boardRoiLabel: "Область платы",
  exclPrefix: "МАСКА:",
  zonesOn: "Зоны:",
  maskBadge: "МАСКА",
  goldenLoaded: "Эталон",
  loadedSuffix: "загружен",

  // Inspection View
  modeLabel: "Режим:",
  openFlirBtn: "Открыть FLIR R-JPEG",
  analyzingBtn: "Анализ...",
  watchFolderBtn: "Следить за папкой",
  stopWatchBtn: "Остановить слежение",
  startSoak: "Таймер прогрева",
  soakDone: "Прогрев завершён ✓",
  soakPrefix: "Прогрев:",
  manual4PtBtn: "Ручная привязка (4 т.)",
  exportHtmlBtn: "Экспорт HTML-отчёта",
  noGoldenWarnPrefix: "Не загружен эталон для стороны:",
  noGoldenWarnSuffix:
    "Нажмите «Правка и зоны» на панели слева, чтобы прикрепить эталонный FLIR C5 R-JPEG.",
  throughBoardTitle: "Сквозная корреляция (Лиц. / Обр.)",
  viewOverlay: "Наложение аномалий",
  viewDelta: "Карта ΔT (конверт)",
  viewUutThermal: "Термограмма платы",
  viewGoldThermal: "Термограмма эталона",
  viewSplit: "Шторка сравнения",
  hoverDefault: "Наведите курсор на плату для точных значений °C",
  hudUut: "Плата",
  hudGold: "Эталон",
  hudRaw: "ΔT прям.",
  hudEnv: "ΔT конв.",
  hudZone: "Зона",
  hudScale: "Шкала",
  hudOob: "Вне границ",
  alignQualityTitle: "Качество совмещения",
  alignLockedBadge: "СОВМЕЩЕНО",
  alignCheckBadge: "ПРОВЕРЬТЕ",
  inliersLabel: "Инлаеры",
  reprojLabel: "Ошибка",
  scaleLabel: "Масштаб",
  irPolishLabel: "Коррекция ИК",
  anomaliesTitle: "Подозрительные аномалии",
  noAnomalies: "Тепловых аномалий выше порогов не обнаружено.",
  vsGold: "Эталон",
  areaLabel: "Площадь",
  zonesLabel: "Зоны",
  recentInspections: "Последние проверки профиля",
  anomaliesCountWord: "аномал.",
  emptyInspectPrompt:
    "Выберите снимок FLIR C5 («Открыть FLIR R-JPEG») или включите «Следить за папкой».",
  autoIngestMsg: "Автозагрузка нового снимка:",
  stoppedWatchMsg: "Наблюдение за папкой остановлено.",
  watchingFolderMsg: "Наблюдение за новыми FLIR*.jpg в папке:",
  exportedHtmlMsg: "HTML-отчёт сохранён:",
  inspectErrorPrefix: "Ошибка анализа:",
  manualAlignErrorPrefix: "Ошибка ручной привязки:",
  pickUutTitle: "Выберите снимок платы FLIR R-JPEG",
  pickWatchTitle: "Выберите папку FLIR C5 для автозагрузки",
  pickExportHtmlTitle: "Выберите папку для сохранения HTML-отчёта",
  pickGoldenTitle: "Выберите эталонный FLIR R-JPEG",

  // Manual 4-point modal
  manualModalTitle: "Ручное совмещение по 4 углам",
  resetPointsBtn: "Сбросить точки",
  apply4PtBtn: "Применить гомографию",
  cancelBtn: "Отмена",
  manualModalHint:
    "Отметьте 4 одинаковых угла платы по порядку на снимке платы и на эталоне.",
  uutRgbLabel: "RGB платы",
  goldenRgbLabel: "RGB эталона",

  // Live Coach
  noCameraOption: "UVC-камера не найдена",
  cameraPrefix: "Камера",
  startUvcBtn: "Запустить UVC",
  stopUvcBtn: "Остановить UVC",
  ghostLabel: "Контур",
  audioChimeLabel: "Звуковой сигнал",
  noGoldenLiveWarn:
    "Сначала загрузите эталонный FLIR R-JPEG для включения помощника наведения.",
  liveTelemetryTitle: "Телеметрия наведения",
  liveLockedTitle: "ЗАХВАТ — Нажмите спуск на FLIR C5",
  liveAdjustTitle: "Подправьте положение",
  liveTiltLabel: "Наклон",
  liveShiftLabel: "Сдвиг",
  livePrompt:
    "Запустите поток FLIR C5 UVC для подсказок по наведению и дистанции параллакса.",
};

const DICTS: Record<Locale, I18nDict> = { en, ru };

interface I18nContextValue {
  locale: Locale;
  setLocale: (l: Locale) => void;
  t: I18nDict;
}

const I18nContext = createContext<I18nContextValue>({
  locale: "en",
  setLocale: () => {},
  t: en,
});

export function I18nProvider({ children }: { children: React.ReactNode }) {
  const [locale, setLocaleState] = useState<Locale>(() => {
    try {
      const saved = localStorage.getItem(STORAGE_KEY);
      return saved === "ru" ? "ru" : "en";
    } catch {
      return "en";
    }
  });

  useEffect(() => {
    document.documentElement.lang = locale;
    try {
      localStorage.setItem(STORAGE_KEY, locale);
    } catch {
      // ignore storage errors
    }
  }, [locale]);

  const setLocale = (next: Locale) => setLocaleState(next);

  return (
    <I18nContext.Provider value={{ locale, setLocale, t: DICTS[locale] }}>
      {children}
    </I18nContext.Provider>
  );
}

export function useI18n() {
  return useContext(I18nContext);
}

export function formatSide(side: BoardSide, locale: Locale): string {
  return side === "front" ? DICTS[locale].front : DICTS[locale].back;
}

export function formatMode(mode: AlignmentMode, locale: Locale): string {
  return mode === "fixed" ? DICTS[locale].fixed : DICTS[locale].handheld;
}

export function formatPolarity(p: AnomalyPolarity, locale: Locale): string {
  if (locale === "en") return p === "hot" ? "HOT" : "COLD";
  return p === "hot" ? "ПЕРЕГРЕВ" : "НЕДОГРЕВ";
}

export function formatSeverity(s: Severity, locale: Locale): string {
  if (locale === "en") return s.toUpperCase();
  if (s === "critical") return "КРИТИЧНО";
  if (s === "warning") return "ВНИМАНИЕ";
  return "ИНФО";
}

export function formatGuidance(lines: string[], locale: Locale): string[] {
  if (locale === "en") return lines;
  return lines.map((line) => {
    if (line === "Alignment locked") return "Совмещение зафиксировано";
    if (line === "Manual 4-point alignment applied") {
      return "Применена ручная привязка по 4 точкам";
    }
    if (line.startsWith("Align board inside frame — searching")) {
      return "Поместите плату в кадр — поиск ключевых точек...";
    }
    if (line.startsWith("Align board inside frame — low")) {
      return "Поместите плату в кадр — мало совпадений";
    }
    if (line.startsWith("Hold steady")) {
      return "Держите камеру ровнее — расчёт положения...";
    }
    if (line === "Shift board/camera left") return "Сдвиньте камеру/плату влево";
    if (line === "Shift board/camera right") return "Сдвиньте камеру/плату вправо";
    if (line === "Shift board/camera up") return "Сдвиньте камеру/плату вверх";
    if (line === "Shift board/camera down") return "Сдвиньте камеру/плату вниз";
    const closer = line.match(/Move closer \(~(\d+)%\)/);
    if (closer) return `Приблизьте камеру (~${closer[1]}%) для фиксации параллакса`;
    const farther = line.match(/Move farther \(~(\d+)%\)/);
    if (farther) return `Отдалите камеру (~${farther[1]}%) для фиксации параллакса`;
    const rot = line.match(/Rotate board by ([-\d.]+)°/);
    if (rot) return `Поверните плату на ${rot[1]}°`;
    const lowIn = line.match(/Low feature lock \((\d+) inliers/);
    if (lowIn) return `Мало совпадений (${lowIn[1]} инлаеров; нужно >= 12)`;
    const err = line.match(/High reprojection error \(([\d.]+) px\)/);
    if (err) return `Высокая ошибка привязки (${err[1]} px)`;
    return line;
  });
}

export function formatAnomalyHints(
  a: ThermalAnomaly,
  medianDelta: number,
  locale: Locale
): string[] {
  if (locale === "en") return a.triage_hints;
  const sign = a.peak_env_delta_c >= 0 ? "+" : "";
  if (a.polarity === "hot") {
    return [
      `Горячая точка ${a.peak_uut_c.toFixed(1)}°C (${sign}${a.peak_env_delta_c.toFixed(1)}°C от эталона).`,
      "Проверьте сопротивление на землю соседней шины (исключите пробой MLCC или КЗ нагрузки перед заменой греющейся ИС/стабилизатора).",
      "Уточните, является ли нагрев первичным дефектом или следствием ограничения тока.",
    ];
  }
  const hints = [
    `Холодная зона ${a.peak_uut_c.toFixed(1)}°C (${sign}${a.peak_env_delta_c.toFixed(1)}°C ниже эталона).`,
    "Проверьте входное/выходное напряжение шины, предохранители, сигналы EN и затворы MOSFET.",
  ];
  if (medianDelta < -3.0) {
    hints.push(
      "Плата в целом холоднее эталона — проверьте время прогрева под нагрузкой."
    );
  }
  return hints;
}

export function formatGlobalShiftWarning(
  medianDelta: number,
  locale: Locale
): string {
  const sign = medianDelta >= 0 ? "+" : "";
  if (locale === "en") {
    return `Board median is ${sign}${medianDelta.toFixed(1)}°C vs Golden (check ambient temp, soak timer, or global power rail droop/overload).`;
  }
  return `Медиана платы ${sign}${medianDelta.toFixed(1)}°C относительно эталона (проверьте температуру в помещении, время прогрева или просадку/перегрузку питания).`;
}

export function formatThroughBoardSummary(
  m: ThroughBoardMatch,
  locale: Locale
): string {
  if (locale === "en") return m.summary;
  const kind =
    m.polarity === "hot"
      ? "сквозной нагрев (силовая ИС / внутреннее КЗ)"
      : "сквозная холодная зона (обесточенный каскад)";
  const fSign = m.front_peak_env_c >= 0 ? "+" : "";
  const bSign = m.back_peak_env_c >= 0 ? "+" : "";
  return `Лиц. #${m.front_anomaly_id} (${fSign}${m.front_peak_env_c.toFixed(1)}°C) совпадает с Обр. #${m.back_anomaly_id} (${bSign}${m.back_peak_env_c.toFixed(1)}°C), расст.=${m.distance_norm.toFixed(3)} → вероятно ${kind}`;
}

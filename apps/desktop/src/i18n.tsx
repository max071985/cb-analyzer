import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import type { ThermalAnomaly } from "./types";

export type Locale = "en" | "ru";

const STORAGE_KEY = "cb-analyzer-locale";

interface I18nContextValue {
  locale: Locale;
  setLocale: (l: Locale) => void;
}

const I18nContext = createContext<I18nContextValue>({ locale: "en", setLocale: () => {} });

export function I18nProvider({ children }: { children: ReactNode }) {
  const [locale, setLocale] = useState<Locale>(() => {
    try {
      return localStorage.getItem(STORAGE_KEY) === "ru" ? "ru" : "en";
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

  const value = useMemo(() => ({ locale, setLocale }), [locale]);
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n() {
  return useContext(I18nContext);
}

/** Text that comes from the Rust side in English, translated here. */
export function formatGuidance(lines: string[], locale: Locale): string[] {
  if (locale === "en") return lines;
  return lines.map((line) => {
    if (line === "Alignment locked") return "Совмещение зафиксировано";
    if (line.startsWith("Poor match with the reference")) {
      return "Плохое совпадение с эталоном: сравнено по просьбе пользователя";
    }
    if (line === "Manual 4-point alignment applied") {
      return "Применена ручная привязка по 4 точкам";
    }
    if (line === "Fixed-stand thermal alignment applied") {
      return "Применено совмещение по тепловому изображению (штатив)";
    }
    if (line.startsWith("The photos did not match")) {
      return "Фотографии не совпали: плата и сторона не подтверждены (сравнение только по температуре)";
    }
    if (line.startsWith("Thermal alignment did not settle")) {
      return "Совмещение по тепловому изображению не сошлось: сдвиньте плату на штативе ближе к её положению на эталоне";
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
    if (line === "Shift camera left (or board right)") return "Сдвиньте камеру влево (или плату вправо)";
    if (line === "Shift camera right (or board left)") return "Сдвиньте камеру вправо (или плату влево)";
    if (line === "Shift camera up (or board down)") return "Сдвиньте камеру вверх (или плату вниз)";
    if (line === "Shift camera down (or board up)") return "Сдвиньте камеру вниз (или плату вверх)";
    // Reports saved by earlier versions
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

/** Reasons the Rust side gives in English, shown after one of our own sentences. */
const REASONS: [RegExp, string][] = [
  [
    /would mirror or badly distort/,
    "С такими углами снимок был бы отражён или сильно искажён: отметьте одни и те же четыре угла в одном порядке на обеих картинках.",
  ],
  [/collinear or degenerate/, "Точки совпадают или лежат на одной прямой: отметьте четыре разных угла."],
  [/^This result has been replaced or the board has changed/, "Этот результат заменён, или плата изменилась. Проверьте снимок ещё раз."],
  [
    /^The reference or board settings changed during the inspection/,
    "Во время проверки изменились эталон или настройки платы. Проверьте снимок ещё раз.",
  ],
  [/^The folder was removed or renamed/, "Папку удалили или переименовали."],
  [/^It was replaced by another folder/, "Её заменили другой папкой с тем же именем."],
  [/^It has not been reachable/, "Она недоступна уже 15 секунд."],
  [/^It could not be told whether this file is new/, "Не удалось понять, новый ли это файл. Если он нужен, импортируйте его из списка."],
  [
    /^The camera is not reachable/,
    "Камера недоступна. Автоимпорт продолжится, когда она снова подключится.",
  ],
  [
    /^Another camera is connected now/,
    "Подключена другая камера. Снимки, которые на ней уже есть, не импортируются — только новые.",
  ],
  [/^The selected device is not a FLIR camera/, "Выбранное устройство — не камера FLIR."],
  [/^The watch failed unexpectedly/, "Внутренняя ошибка."],
  [/^camera device not found/, "Камера не найдена."],
  [/^Tried 3 times: /, "Три попытки не удались: "],
  [/^Watching it failed: /, "Сбой слежения: "],
  [/^The files on the camera cannot be read \(/, "Файлы на камере не читаются ("],
  // Updates
  [/^Could not reach GitHub/, "Нет связи с GitHub. Проверьте подключение к интернету и повторите."],
  [/^The download was interrupted/, "Загрузка прервалась. Проверьте подключение к интернету и повторите."],
  [/^The download is damaged/, "Загруженный файл повреждён. Повторите."],
  [/^GitHub API rate limit reached/, "Слишком много запросов к GitHub. Повторите позже."],
  [/^Could not save the download: /, "Не удалось сохранить загрузку: "],
  [/^Could not read the download: /, "Не удалось прочитать загруженный файл: "],
  [/^The program folder cannot be changed: /, "Нельзя изменить папку программы: "],
  [/^Your data could not be backed up, so nothing was changed: /, "Не удалось сделать копию данных, поэтому ничего не изменено: "],
  [/^The update could not be started: /, "Не удалось начать обновление: "],
  [/^The download could not be unpacked: /, "Не удалось распаковать загруженный файл: "],
  [/^The program files could not be replaced: /, "Не удалось заменить файлы программы: "],
  [/^The program files were not replaced/, "Файлы программы не заменились."],
  [/^The setup program could not be started: /, "Не удалось запустить установщик: "],
  [/^The setup program failed \(/, "Установщик завершился с ошибкой ("],
  [/^The installation was cancelled/, "Установка отменена."],
  [/^An update is already in progress/, "Обновление уже выполняется."],
];

export function formatReason(message: string, locale: Locale): string {
  if (locale === "en") return message;
  const hit = REASONS.find(([re]) => re.test(message));
  if (!hit) return message;
  // Texts that end in ": " or "(" are followed by details from the system, kept as they are.
  return /[(\s]$/.test(hit[1]) ? message.replace(hit[0], hit[1]) : hit[1];
}

export function formatAnomalyHints(
  a: ThermalAnomaly,
  medianDelta: number,
  locale: Locale
): string[] {
  if (locale === "en") return a.triage_hints;
  const sign = a.peak_env_delta_c >= 0 ? "+" : "";
  const atLeast = a.at_scale_max ? "≥ " : "";
  if (a.polarity === "hot") {
    // The hottest pixel and the largest difference can be two different spots.
    const over = a.peak_env_delta_c > 0 ? ` (до ${sign}${a.peak_env_delta_c.toFixed(1)}°C выше эталона)` : "";
    return [
      a.no_reference
        ? `Горячая точка ${atLeast}${a.peak_uut_c.toFixed(1)}°C: выше аварийной температуры ${a.peak_gold_c.toFixed(1)}°C. В эталоне здесь нет температур.`
        : `Горячая точка ${atLeast}${a.peak_uut_c.toFixed(1)}°C${over}.`,
      ...(a.at_scale_max
        ? ["Показание на верхней границе шкалы: деталь может быть намного горячее. Переснимите с более высоким максимумом шкалы."]
        : []),
      "Проверьте сопротивление на землю соседней шины (исключите пробой MLCC или КЗ нагрузки перед заменой греющейся ИС/стабилизатора).",
      "Уточните, является ли нагрев первичным дефектом или следствием ограничения тока.",
    ];
  }
  const hints = [
    `Холодная зона ${atLeast}${a.peak_uut_c.toFixed(1)}°C (до ${sign}${a.peak_env_delta_c.toFixed(1)}°C относительно эталона).`,
    "Проверьте входное/выходное напряжение шины, предохранители, сигналы EN и затворы MOSFET.",
  ];
  if (medianDelta < -3.0) {
    hints.push(
      "Плата в целом холоднее эталона — проверьте время прогрева под нагрузкой."
    );
  }
  return hints;
}

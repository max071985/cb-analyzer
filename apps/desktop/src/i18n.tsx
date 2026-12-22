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
  const atLeast = a.at_scale_max ? "≥ " : "";
  if (a.polarity === "hot") {
    return [
      `Горячая точка ${atLeast}${a.peak_uut_c.toFixed(1)}°C (${sign}${a.peak_env_delta_c.toFixed(1)}°C от эталона).`,
      "Проверьте сопротивление на землю соседней шины (исключите пробой MLCC или КЗ нагрузки перед заменой греющейся ИС/стабилизатора).",
      "Уточните, является ли нагрев первичным дефектом или следствием ограничения тока.",
    ];
  }
  const hints = [
    `Холодная зона ${atLeast}${a.peak_uut_c.toFixed(1)}°C (${sign}${a.peak_env_delta_c.toFixed(1)}°C ниже эталона).`,
    "Проверьте входное/выходное напряжение шины, предохранители, сигналы EN и затворы MOSFET.",
  ];
  if (medianDelta < -3.0) {
    hints.push(
      "Плата в целом холоднее эталона — проверьте время прогрева под нагрузкой."
    );
  }
  return hints;
}

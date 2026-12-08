import { useMemo } from "react";
import { useI18n, type Locale } from "../../i18n";

const MINUS = "−";
const NBSP = " ";

/** The one temperature formatter. `signed` adds + or U+2212 (for differences). */
export function formatTemp(locale: Locale, v: number, signed = false, unit = true): string {
  const abs = Math.abs(v);
  const body = new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(abs);
  const zero = Number(abs.toFixed(1)) === 0;
  const sign = zero ? "" : v < 0 ? MINUS : signed ? "+" : "";
  return `${sign}${body}${unit ? NBSP + "°C" : ""}`;
}

export function formatNumber(locale: Locale, v: number, digits = 2): string {
  return new Intl.NumberFormat(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits }).format(v);
}

export function useFmt() {
  const { locale } = useI18n();
  return useMemo(
    () => ({
      locale,
      temp: (v: number, unit = true) => formatTemp(locale, v, false, unit),
      delta: (v: number, unit = true) => formatTemp(locale, v, true, unit),
      num: (v: number, digits = 2) => formatNumber(locale, v, digits),
      date: (secs: string | number) => {
        const n = Number(secs);
        if (!Number.isFinite(n)) return "";
        return new Intl.DateTimeFormat(locale, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }).format(new Date(n * 1000));
      },
    }),
    [locale],
  );
}

/** Same as `ok` check for temperature array values (the backend sends NaN as null). */
export const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

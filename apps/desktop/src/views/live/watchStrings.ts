import { formatReason } from "../../i18n";
import { defineStrings } from "../../useStrings";

export const watchStrings = defineStrings({
  en: {
    chip: "Camera auto-import on",
    chipTitle: "Every shutter press on the camera is imported. Click to stop.",
    imported: (name: string) => `Imported radiometric capture ${name}`,
    startFailed: (why: string) => `Auto-import could not start. ${why}`,
    importFailed: (name: string, why: string) => `Could not import ${name} from the camera. ${why}`,
    problem: (why: string) => why,
    ended: (why: string) => `Auto-import stopped. ${why}`,
    retry: "Try again",
  },
  ru: {
    chip: "Автоимпорт с камеры включён",
    chipTitle: "Каждое нажатие спуска на камере импортируется. Нажмите, чтобы остановить.",
    imported: (name: string) => `Импортирован радиометрический снимок ${name}`,
    startFailed: (why: string) => `Не удалось запустить автоимпорт. ${formatReason(why, "ru")}`,
    importFailed: (name: string, why: string) => `Не удалось импортировать ${name} с камеры. ${formatReason(why, "ru")}`,
    problem: (why: string) => formatReason(why, "ru"),
    ended: (why: string) => `Автоимпорт остановлен. ${formatReason(why, "ru")}`,
    retry: "Повторить",
  },
});

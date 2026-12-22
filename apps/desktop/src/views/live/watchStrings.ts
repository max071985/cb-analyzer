import { defineStrings } from "../../useStrings";

export const watchStrings = defineStrings({
  en: {
    chip: "Camera auto-import on",
    chipTitle: "Every shutter press on the camera is imported. Click to stop.",
    imported: (name: string) => `Imported radiometric capture ${name}`,
    startFailed: (why: string) => `Auto-import could not start. ${why}`,
    importFailed: (name: string, why: string) => `Could not import ${name} from the camera. ${why}`,
    aCapture: "a capture",
    ended: (why: string) => `Auto-import stopped. ${why}`,
    retry: "Try again",
  },
  ru: {
    chip: "Автоимпорт с камеры включён",
    chipTitle: "Каждое нажатие спуска на камере импортируется. Нажмите, чтобы остановить.",
    imported: (name: string) => `Импортирован радиометрический снимок ${name}`,
    startFailed: (why: string) => `Не удалось запустить автоимпорт. ${why}`,
    importFailed: (name: string, why: string) => `Не удалось импортировать ${name} с камеры. ${why}`,
    aCapture: "снимок",
    ended: (why: string) => `Автоимпорт остановлен. ${why}`,
    retry: "Повторить",
  },
});

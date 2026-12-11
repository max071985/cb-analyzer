import type { Locale } from "../../i18n";
import type { AlignmentMode } from "../../types";

/** What went wrong with a capture, worked out from the backend's (English) error text. */
export type GuideId =
  | "resavedFlir"
  | "otherCamera"
  | "noThermal"
  | "notCapture"
  | "damaged"
  | "tooLarge"
  | "unreadable"
  | "poorMatch"
  | "alignment"
  | "other";

export interface CaptureGuide {
  id: GuideId;
  title: string;
  steps: string[];
  /** Offer "Retry in Stand mode": alignment failed in Handheld and the file can be run again. */
  retryStand: boolean;
}

/** Matches stable fragments of the messages built in `cb_core::flir`, `cb_core::align` and the OS. */
export function classifyCaptureError(message: string): GuideId {
  const m = message.toLowerCase();
  if (m.includes("no flir radiometric data")) {
    if (m.includes("re-saved, compressed, or exported")) return "resavedFlir";
    if (m.includes("requires an original radiometric flir")) return "otherCamera";
    return "noThermal";
  }
  if (
    m.includes("missing soi marker") ||
    m.includes("expected 0xff marker") ||
    m.includes("invalid segment length") ||
    m.includes("truncated segment length") ||
    m.includes("image decode error")
  ) {
    return "notCapture";
  }
  if (m.includes("64 mib")) return "tooLarge";
  if (
    m.includes("invalid or missing flir fff container") ||
    m.includes("missing fff record") ||
    m.includes("pixel count mismatch") ||
    m.includes("truncated") ||
    m.includes("out of bounds") ||
    m.includes("offset overflow")
  ) {
    return "damaged";
  }
  if (
    m.includes("os error 2") ||
    m.includes("os error 3") ||
    m.includes("os error 5") ||
    m.includes("os error 32") ||
    m.includes("cannot find") ||
    m.includes("not a regular file") ||
    m.includes("access is denied")
  ) {
    return "unreadable";
  }
  // Before "alignment": its message starts with "alignment failed:" too (`cb_core::align::POOR_MATCH`).
  if (m.includes("poor match with the reference")) return "poorMatch";
  if (
    m.includes("alignment failed") ||
    m.includes("insufficient sift") ||
    m.includes("too few descriptor") ||
    m.includes("ransac") ||
    m.includes("homography") ||
    m.includes("pip transform")
  ) {
    return "alignment";
  }
  return "other";
}

type Text = { title: string; steps: string[] };

const TEXT: Record<Locale, Record<GuideId, Text>> = {
  en: {
    resavedFlir: {
      title: "This FLIR file has lost its temperature data",
      steps: [
        "Copy the original FLIRxxxx.jpg from the camera again: Camera snapshot → Import, or File Explorer.",
        "Do not open and save it in a photo editor, and do not send it through chat or email apps that shrink pictures.",
        "If you export from FLIR software, export the radiometric .jpg, not a picture or report.",
      ],
    },
    otherCamera: {
      title: "This picture was not taken by a FLIR thermal camera",
      steps: [
        "Use a capture from the FLIR camera: its original .jpg, or a .fff.",
        "No file at hand? Use Calibrated video to capture straight from the FLIR C5's live video.",
      ],
    },
    noThermal: {
      title: "This picture has no temperature data",
      steps: [
        "Screenshots, photos of a screen and Save preview PNG snapshots are pictures only.",
        "Use the camera's original .jpg: Choose capture, or Camera snapshot → Import.",
        "Or capture with Calibrated video.",
      ],
    },
    notCapture: {
      title: "This is not a thermal capture file",
      steps: [
        "Pick a .jpg or .fff saved by the FLIR camera.",
        "Renaming a file to .jpg does not change what is inside it.",
      ],
    },
    damaged: {
      title: "The capture file is incomplete or damaged",
      steps: [
        "If the file was still being copied, wait a moment and try again.",
        "Copy it from the camera again: Camera snapshot → Import, or File Explorer.",
        "If every file from one place fails, check the cable, card or disk.",
      ],
    },
    tooLarge: {
      title: "This file is too large to be one capture",
      steps: [
        "A capture is a single FLIRxxxx.jpg of a few hundred KB.",
        "Videos, sequences and archives are not supported: pick one picture.",
      ],
    },
    unreadable: {
      title: "The file could not be read",
      steps: [
        "It may have been moved, renamed or deleted since it was chosen.",
        "Another program may have it open: close it and try again.",
        "Choose the file again.",
      ],
    },
    poorMatch: {
      title: "Poor match: this capture does not look like the reference",
      steps: [
        "Check the Front / Back switch at the top: it must be set to the side of the board you photographed.",
        "Check the board profile selected at the top left is the board you photographed. Each board and side has its own reference.",
        "If both are right, retake the shot with the whole board in the frame, from about the same distance and angle as the reference. Aim helps line it up.",
      ],
    },
    alignment: {
      title: "The capture could not be lined up with the reference",
      steps: [
        "Get the whole board in the frame, from about the same distance and angle as the reference.",
        "Check it is the same board and the same side as the reference.",
        "Hold still: a blurry shot has too few details to match.",
        "Camera on a stand, fixed above the board? Retry in Stand mode.",
        "Otherwise retake it: Aim lines the camera up with the reference before you press the shutter.",
      ],
    },
    other: {
      title: "",
      steps: [],
    },
  },
  ru: {
    resavedFlir: {
      title: "Этот файл FLIR потерял тепловые данные",
      steps: [
        "Скопируйте исходный FLIRxxxx.jpg с камеры заново: «Снимок с камеры» → Импорт или Проводник.",
        "Не открывайте и не пересохраняйте его в фоторедакторе и не пересылайте через мессенджеры и почту, которые сжимают картинки.",
        "При экспорте из программ FLIR выбирайте радиометрический .jpg, а не картинку или отчёт.",
      ],
    },
    otherCamera: {
      title: "Этот снимок сделан не тепловизором FLIR",
      steps: [
        "Используйте снимок с камеры FLIR: исходный .jpg или .fff.",
        "Нет файла? Снимите кадр через «Калиброванное видео» прямо из живого видео FLIR C5.",
      ],
    },
    noThermal: {
      title: "В этой картинке нет тепловых данных",
      steps: [
        "Скриншоты, фото экрана и снимки «Сохранить PNG превью» — это только картинки.",
        "Используйте исходный .jpg камеры: «Выбрать снимок» или «Снимок с камеры» → Импорт.",
        "Или снимите кадр через «Калиброванное видео».",
      ],
    },
    notCapture: {
      title: "Это не файл теплового снимка",
      steps: [
        "Выберите .jpg или .fff, сохранённый камерой FLIR.",
        "Переименование файла в .jpg не меняет его содержимое.",
      ],
    },
    damaged: {
      title: "Файл снимка неполный или повреждён",
      steps: [
        "Если файл ещё копировался, подождите и повторите.",
        "Скопируйте его с камеры заново: «Снимок с камеры» → Импорт или Проводник.",
        "Если не открываются все файлы из одного места, проверьте кабель, карту или диск.",
      ],
    },
    tooLarge: {
      title: "Файл слишком большой для одного снимка",
      steps: [
        "Снимок — это один FLIRxxxx.jpg размером в несколько сотен КБ.",
        "Видео, серии и архивы не поддерживаются: выберите один снимок.",
      ],
    },
    unreadable: {
      title: "Не удалось прочитать файл",
      steps: [
        "Возможно, после выбора его переместили, переименовали или удалили.",
        "Возможно, его держит открытым другая программа: закройте её и повторите.",
        "Выберите файл ещё раз.",
      ],
    },
    poorMatch: {
      title: "Плохое совпадение: снимок не похож на эталон",
      steps: [
        "Проверьте переключатель «Лицевая / Обратная» вверху: он должен стоять на той стороне платы, которую вы сняли.",
        "Проверьте, что вверху слева выбран профиль именно той платы, которую вы сняли. У каждой платы и стороны свой эталон.",
        "Если всё верно, переснимите плату целиком, примерно с того же расстояния и под тем же углом, что и эталон. «Наведение» поможет совместить камеру.",
      ],
    },
    alignment: {
      title: "Не удалось совместить снимок с эталоном",
      steps: [
        "Снимайте плату целиком, примерно с того же расстояния и под тем же углом, что и эталон.",
        "Проверьте, что это та же плата и та же сторона, что и у эталона.",
        "Держите камеру неподвижно: на смазанном снимке слишком мало деталей.",
        "Камера закреплена на штативе над платой? Повторите в режиме «Штатив».",
        "Иначе переснимите: «Наведение» поможет совместить камеру с эталоном до нажатия спуска.",
      ],
    },
    other: {
      title: "",
      steps: [],
    },
  },
};

export function captureGuide(
  message: string,
  locale: Locale,
  ctx: { mode?: AlignmentMode; hasPath: boolean },
): CaptureGuide {
  const id = classifyCaptureError(message);
  const t = TEXT[locale][id];
  return { id, title: t.title, steps: t.steps, retryStand: id === "alignment" && ctx.mode === "handheld" && ctx.hasPath };
}

import { defineStrings } from "../useStrings";

const ruPlural = new Intl.PluralRules("ru");
/** Russian noun form for `n`: one / few / many. */
const ru3 = (n: number, one: string, few: string, many: string) => {
  const c = ruPlural.select(n);
  return c === "one" ? one : c === "few" ? few : many;
};

/** App shell and session-store messages. */
export const strings = defineStrings({
  en: {
    front: "Front",
    back: "Back",
    side: "Board side",
    aim: "Aim",
    aimTitle: "Line up the camera with the reference",
    aimExit: "Back to inspection",
    settings: "Settings",
    home: "Home: back to choosing a capture",
    watching: (dir: string) => `Watching ${dir}`,
    watchingTitle: "Stop watching this folder",
    warmUp: (left: string) => `Warm-up ${left}`,
    warmUpTitle: "Cancel the warm-up timer",
    warmDone: "Warm-up finished. Ready to capture.",
    loadFailed: (e: string) => `Could not load your boards. ${e}`,
    retry: "Retry",
    imported: (name: string) => `Imported ${name}`,
    importFailed: (e: string) => `Could not import the board. ${e}`,
    exportedBoard: (path: string) => `Board saved to ${path}`,
    exportBoardFailed: (e: string) => `Could not export the board. ${e}`,
    reportSaved: (path: string) => `Report saved to ${path}`,
    reportFailed: (e: string) => `Could not save the report. ${e}`,
    referenceSaved: (side: string) => `Reference for the ${side} saved`,
    watchFailed: (e: string) => `Could not watch that folder. ${e}`,
    watchSkipped: (side: string) => `New capture ignored: this board has no ${side} reference yet.`,
    watchStarted: (dir: string) => `Watching ${dir}. Each new .jpg or .fff saved there from now on is inspected.`,
    watchStartedExisting: (n: number) =>
      `Watching. The ${n} ${n === 1 ? "capture" : "captures"} already in this folder ${n === 1 ? "is" : "are"} left alone: only files saved from now on are inspected.`,
    watchWrongLevel: (sub: string, n: number) =>
      `This folder has no captures of its own, but its subfolder ${sub} has ${n}. Only the folder you pick is watched, not its subfolders.`,
    watchSubfolder: (sub: string) => `Watch ${sub}`,
    watchOnlyImages: (n: number) =>
      `This folder has ${n} ${n === 1 ? "image" : "images"} (PNG, BMP…) but no .jpg or .fff captures. Screenshots and exported pictures have no temperatures: save or copy the camera's original files here.`,
    watchNeedsReference: (side: string) =>
      `Watching, but the ${side} has no reference yet: new captures are skipped until you add one.`,
    addBoardFirst: "Add a board first, then drop the capture again.",
    themeInstalled: (name: string) => `Theme ${name} installed`,
    themeFailed: (e: string) => `Could not install the theme. ${e}`,
    pickCapture: "Choose a capture",
    pickReference: "Choose a reference capture",
    pickWatch: "Choose the folder to watch",
    pickReport: "Choose where to save the report",
    pickImport: "Import a board",
    pickExport: "Export this board",
    sideFront: "front",
    sideBack: "back",
    unsupported: "That file type is not supported.",
    oneReference: "Drop a single capture of a good board to use as the reference.",
    manualFailed: (e: string) => `Could not align by hand. ${e}`,
  },
  ru: {
    front: "Лицевая",
    back: "Обратная",
    side: "Сторона платы",
    aim: "Наведение",
    aimTitle: "Совместить камеру с эталоном",
    aimExit: "Вернуться к проверке",
    settings: "Настройки",
    home: "На главную: выбор снимка",
    watching: (dir: string) => `Слежу за ${dir}`,
    watchingTitle: "Перестать следить за папкой",
    warmUp: (left: string) => `Прогрев ${left}`,
    warmUpTitle: "Отменить таймер прогрева",
    warmDone: "Прогрев завершён. Можно снимать.",
    loadFailed: (e: string) => `Не удалось загрузить список плат. ${e}`,
    retry: "Повторить",
    imported: (name: string) => `Плата «${name}» импортирована`,
    importFailed: (e: string) => `Не удалось импортировать плату. ${e}`,
    exportedBoard: (path: string) => `Плата сохранена: ${path}`,
    exportBoardFailed: (e: string) => `Не удалось экспортировать плату. ${e}`,
    reportSaved: (path: string) => `Отчёт сохранён: ${path}`,
    reportFailed: (e: string) => `Не удалось сохранить отчёт. ${e}`,
    referenceSaved: (side: string) => `Эталон (${side}) сохранён`,
    watchFailed: (e: string) => `Не удалось следить за этой папкой. ${e}`,
    watchSkipped: (side: string) => `Новый снимок пропущен: у платы нет эталона (${side}).`,
    watchStarted: (dir: string) => `Слежу за ${dir}. Каждый новый .jpg или .fff, сохранённый туда с этого момента, будет проверен.`,
    watchStartedExisting: (n: number) =>
      `Слежу. ${n} ${ru3(n, "снимок", "снимка", "снимков")} в папке уже ${ru3(n, "лежит", "лежат", "лежат")} и не проверяются: проверяются только файлы, сохранённые с этого момента.`,
    watchWrongLevel: (sub: string, n: number) =>
      `В самой папке нет снимков, но во вложенной папке ${sub} их ${n}. Слежение идёт только за выбранной папкой, без вложенных.`,
    watchSubfolder: (sub: string) => `Следить за ${sub}`,
    watchOnlyImages: (n: number) =>
      `В папке ${n} ${ru3(n, "изображение", "изображения", "изображений")} (PNG, BMP…), но нет снимков .jpg или .fff. В скриншотах и экспортированных картинках нет температур: сохраняйте или копируйте сюда исходные файлы камеры.`,
    watchNeedsReference: (side: string) =>
      `Слежу, но у стороны (${side}) ещё нет эталона: новые снимки будут пропускаться, пока вы его не добавите.`,
    addBoardFirst: "Сначала добавьте плату, затем перетащите снимок ещё раз.",
    themeInstalled: (name: string) => `Тема «${name}» установлена`,
    themeFailed: (e: string) => `Не удалось установить тему. ${e}`,
    pickCapture: "Выберите снимок",
    pickReference: "Выберите эталонный снимок",
    pickWatch: "Выберите папку для слежения",
    pickReport: "Выберите, куда сохранить отчёт",
    pickImport: "Импорт платы",
    pickExport: "Экспорт платы",
    sideFront: "лицевая сторона",
    sideBack: "обратная сторона",
    unsupported: "Такой тип файла не поддерживается.",
    oneReference: "Перетащите один снимок исправной платы: он станет эталоном.",
    manualFailed: (e: string) => `Не удалось совместить вручную. ${e}`,
  },
});

export type ShellStrings = typeof strings.en;

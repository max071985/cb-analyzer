import { defineStrings } from "../../useStrings";

function pluralRu(n: number): "one" | "few" | "many" | "other" {
  return new Intl.PluralRules("ru").select(n) as "one" | "few" | "many" | "other";
}

export const strings = defineStrings({
  en: {
    title: "Settings",
    theme: "Theme",
    language: "Language",
    system: "System",
    byAuthor: (a: string) => `by ${a}`,
    lowContrast: "Low contrast",
    lowContrastTip: "The text is hard to tell apart from the background.",
    remove: (name: string) => `Remove ${name}`,
    removeTitle: (name: string) => `Remove ${name}?`,
    removeBody: "The theme file is deleted from this computer. You can install it again from the .cbtheme file.",
    removeConfirm: "Remove",
    removed: (name: string) => `${name} removed`,
    removeFailed: "The theme could not be removed:",
    install: "Install theme...",
    installTitle: "Choose a theme file",
    installed: (name: string) => `${name} installed and applied`,
    installFailed: "Theme not installed:",
    saveCopy: "Save a copy...",
    saveCopyTitle: "Save a copy of this theme",
    copySuffix: "copy",
    saved: (file: string) => `Saved ${file}. Edit it in a text editor, then install it.`,
    saveFailed: "Could not save the theme:",
    dropHint: "You can also drop a .cbtheme file anywhere in the window.",
    help: "Help",
    openManual: "Open user manual",
    manualFailed: "Could not open the manual:",
    skipped: (n: number) => (n === 1 ? "1 theme file could not be read" : `${n} theme files could not be read`),
  },
  ru: {
    title: "Настройки",
    theme: "Тема",
    language: "Язык",
    system: "Системная",
    byAuthor: (a: string) => `автор: ${a}`,
    lowContrast: "Низкий контраст",
    lowContrastTip: "Текст плохо виден на этом фоне.",
    remove: (name: string) => `Удалить тему «${name}»`,
    removeTitle: (name: string) => `Удалить тему «${name}»?`,
    removeBody: "Файл темы будет удалён с этого компьютера. Позже его можно установить снова из файла .cbtheme.",
    removeConfirm: "Удалить",
    removed: (name: string) => `Тема «${name}» удалена`,
    removeFailed: "Не удалось удалить тему:",
    install: "Установить тему...",
    installTitle: "Выберите файл темы",
    installed: (name: string) => `Тема «${name}» установлена и применена`,
    installFailed: "Тема не установлена:",
    saveCopy: "Сохранить копию...",
    saveCopyTitle: "Сохранить копию этой темы",
    copySuffix: "копия",
    saved: (file: string) => `Сохранено: ${file}. Измените файл в текстовом редакторе и установите его.`,
    saveFailed: "Не удалось сохранить тему:",
    dropHint: "Файл .cbtheme можно также перетащить в любое место окна.",
    help: "Справка",
    openManual: "Открыть руководство",
    manualFailed: "Не удалось открыть руководство:",
    skipped: (n: number) => {
      const k = pluralRu(n);
      if (k === "one") return `${n} файл темы не удалось прочитать`;
      if (k === "few") return `${n} файла тем не удалось прочитать`;
      return `${n} файлов тем не удалось прочитать`;
    },
  },
});

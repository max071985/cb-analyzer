import { useI18n } from "./i18n";

type StringValue = string | ((...args: never[]) => string);

export interface Strings<E> {
  en: E;
  ru: E;
}

/** `ru` must have exactly the keys (and value shapes) of `en`. */
export function defineStrings<E extends Record<string, StringValue>>(dict: {
  en: E;
  ru: NoInfer<{ [K in keyof E]: E[K] }>;
}): Strings<E> {
  return dict;
}

export function useStrings<E>(strings: Strings<E>): E {
  const { locale } = useI18n();
  return strings[locale];
}

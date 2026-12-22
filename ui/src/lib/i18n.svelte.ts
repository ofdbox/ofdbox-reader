/**
 * Reader UI localization state. The dictionaries live in `./locales`; the reactive
 * `strings` proxy follows the active locale so components can keep reading `strings.*`.
 */
import {
  dictionaries,
  isLocale,
  resolveLanguageTag,
  type Locale,
  type LocalePreference,
  type Strings
} from './locales';

export { LANGUAGE_OPTIONS } from './locales';
export type { Locale, LocalePreference, Strings } from './locales';

const LOCALE_KEY = 'ofdbox.reader.locale.v1';

function loadPreference(): LocalePreference {
  try {
    const stored = localStorage.getItem(LOCALE_KEY);
    if (stored === 'system' || (stored !== null && isLocale(stored))) return stored;
  } catch {
    // Storage can be unavailable; fall back to the system language.
  }
  return 'system';
}

function detectSystemLocale(): Locale {
  if (typeof navigator === 'undefined') return 'zh-CN';
  const languages = navigator.languages?.filter(Boolean) ?? [];
  const candidates =
    languages.length > 0 ? languages : navigator.language ? [navigator.language] : [];
  for (const language of candidates) {
    const resolved = resolveLanguageTag(language);
    if (resolved) return resolved;
  }
  return candidates.length > 0 ? 'en' : 'zh-CN';
}

function resolveLocale(preference: LocalePreference, system: Locale): Locale {
  return preference === 'system' ? system : preference;
}

const initialPreference = loadPreference();

export const i18n = $state({
  preference: initialPreference as LocalePreference,
  locale: resolveLocale(initialPreference, detectSystemLocale()) as Locale
});

export function setLocalePreference(preference: LocalePreference): void {
  i18n.preference = preference;
  i18n.locale = resolveLocale(preference, detectSystemLocale());
  try {
    localStorage.setItem(LOCALE_KEY, preference);
  } catch {
    // The current session still uses the new language.
  }
  applyDocumentLocale();
}

export function applyDocumentLocale(): void {
  if (typeof document !== 'undefined') document.documentElement.lang = i18n.locale;
}

function currentStrings(): Strings {
  return dictionaries[i18n.locale];
}

/**
 * Reactive facade over the active dictionary. Reading a property during render tracks the
 * locale state, so switching languages re-renders every label without reloading the page.
 */
export const strings: Strings = new Proxy({} as Strings, {
  get(_target, property) {
    return currentStrings()[property as keyof Strings];
  }
});

applyDocumentLocale();

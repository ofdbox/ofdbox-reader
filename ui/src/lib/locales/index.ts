/** Supported UI locales and their dictionaries. */
import { zhCN, type Strings } from './zh-CN';
import { zhTW } from './zh-TW';
import { en } from './en';
import { ja } from './ja';
import { ko } from './ko';
import { es } from './es';
import { fr } from './fr';
import { de } from './de';
import { ptBR } from './pt-BR';

export type Locale =
  | 'zh-CN'
  | 'zh-TW'
  | 'en'
  | 'ja'
  | 'ko'
  | 'es'
  | 'fr'
  | 'de'
  | 'pt-BR';

export type LocalePreference = 'system' | Locale;
export type { Strings };

export const dictionaries: Record<Locale, Strings> = {
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  en,
  ja,
  ko,
  es,
  fr,
  de,
  'pt-BR': ptBR
};

export interface LanguageOption {
  value: Locale;
  label: string;
}

/** Language names are always shown in their own language so the selector is easy to scan. */
export const LANGUAGE_OPTIONS: readonly LanguageOption[] = [
  { value: 'zh-CN', label: '简体中文' },
  { value: 'zh-TW', label: '繁體中文' },
  { value: 'en', label: 'English' },
  { value: 'ja', label: '日本語' },
  { value: 'ko', label: '한국어' },
  { value: 'es', label: 'Español' },
  { value: 'fr', label: 'Français' },
  { value: 'de', label: 'Deutsch' },
  { value: 'pt-BR', label: 'Português (Brasil)' }
];

export function isLocale(value: string): value is Locale {
  return Object.prototype.hasOwnProperty.call(dictionaries, value);
}

/**
 * Map a BCP 47 language tag to a supported UI locale.
 *
 * Traditional Chinese regions and scripts use `zh-TW`; all Portuguese variants currently use
 * Brazilian Portuguese; other unsupported tags return null so callers can fall back.
 */
export function resolveLanguageTag(tag: string): Locale | null {
  const lower = tag.toLowerCase().replace(/_/g, '-');
  if (
    lower === 'zh-tw' ||
    lower === 'zh-hk' ||
    lower === 'zh-mo' ||
    lower.startsWith('zh-hant')
  ) {
    return 'zh-TW';
  }
  if (lower.startsWith('zh')) return 'zh-CN';
  if (lower.startsWith('ja')) return 'ja';
  if (lower.startsWith('ko')) return 'ko';
  if (lower.startsWith('es')) return 'es';
  if (lower.startsWith('fr')) return 'fr';
  if (lower.startsWith('de')) return 'de';
  if (lower.startsWith('pt')) return 'pt-BR';
  if (lower.startsWith('en')) return 'en';
  return null;
}

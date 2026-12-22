/** Small formatting helpers shared by the home and reader screens. */

import { strings } from './strings';

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '';
  const units = ['B', 'KB', 'MB', 'GB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 10 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

/** `今天 14:32` / `昨天 09:18` / `10月28日`. */
export function formatOpenedAt(timestamp: number, now = Date.now()): string {
  const date = new Date(timestamp);
  const today = new Date(now);
  const startOfToday = new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime();
  const time = `${String(date.getHours()).padStart(2, '0')}:${String(date.getMinutes()).padStart(2, '0')}`;
  if (timestamp >= startOfToday) return strings.dateToday(time);
  if (timestamp >= startOfToday - 86_400_000) return strings.dateYesterday(time);
  return strings.dateMonthDay(date.getMonth() + 1, date.getDate());
}

/** Relative path shown under a recent entry (the design shows the folder). */
export function folderOf(path: string): string {
  const normalized = path.replace(/[\\/]+$/, '');
  const index = Math.max(normalized.lastIndexOf('\\'), normalized.lastIndexOf('/'));
  return index > 0 ? normalized.slice(0, index) : normalized;
}

export function fileNameOf(path: string): string {
  const normalized = path.replace(/[\\/]+$/, '');
  const index = Math.max(normalized.lastIndexOf('\\'), normalized.lastIndexOf('/'));
  return index >= 0 ? normalized.slice(index + 1) : normalized;
}

/** True for the URIs Android's document picker returns instead of plain paths. */
export function isDocumentUri(path: string): boolean {
  return path.startsWith('content://') || path.startsWith('file://');
}

function safeDecode(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

/**
 * Readable part of an Android SAF document id.
 *
 * `content://com.android.externalstorage.documents/document/primary%3ADownload%2F%E5%90%88%E5%90%8C.pdf`
 * becomes `合同.pdf`. Providers that only hand out an opaque id (`msf:1000000123`) return
 * null, because nothing in the URI names the file.
 */
function safSegments(path: string): string[] {
  const decoded = safeDecode(path);
  const marker = decoded.indexOf('/document/');
  const raw = marker >= 0 ? decoded.slice(marker + '/document/'.length) : decoded;
  const id = raw.split('?')[0];
  const afterColon = id.includes(':') ? id.slice(id.indexOf(':') + 1) : id;
  return afterColon.split('/').filter(Boolean);
}

/** Display name for a path or a document URI, or null when the source is opaque. */
export function displayNameOf(path: string): string | null {
  if (!isDocumentUri(path)) {
    const name = fileNameOf(path);
    return name.length > 0 ? name : null;
  }
  const segments = safSegments(path);
  const candidate = segments.length > 0 ? segments[segments.length - 1] : '';
  // A bare numeric id carries no information; the caller falls back to the engine name.
  if (!candidate || !candidate.includes('.')) return null;
  return candidate;
}

/** Folder label under a recent entry: the decoded folder, the provider, or the path. */
export function sourceLabelOf(path: string): string {
  if (!isDocumentUri(path)) return folderOf(path);
  const segments = safSegments(path);
  if (segments.length > 1) return segments.slice(0, -1).join('/');
  const match = /^content:\/\/([^/]+)\//.exec(path);
  return match ? match[1] : '';
}
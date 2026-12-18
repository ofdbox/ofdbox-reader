/**
 * CJK font loading.
 *
 * Faces come from two places: the machine itself (Local Font Access API, desktop Chromium) and
 * the files shipped under `ui/public/fonts/`. A face installed locally is used first, so a
 * desktop that already has 宋体 does not download three megabytes for it.
 *
 * Only documents that can name a face without embedding it pay for this: OFD, DOCX, PPTX
 * and Markdown always ask, PDFs only when the engine reports missing fonts.
 */

import type { DocInfo, ReaderPort } from './port';

/** A shipped face; the aliases are how a document or the OS may name it. */
interface ShippedFace {
  id: string;
  file: string;
  aliases: string[];
  /** `fallback` faces are the CJK ones; `face` faces are matched by family name. */
  role: 'fallback' | 'face';
}

/** Faces shipped with the app (Google Noto GB2312 subsets, SIL OFL 1.1, see fonts/OFL.txt). */
const FACES: ShippedFace[] = [
  {
    id: 'hei',
    file: 'fonts/ofdbox-hei-gb2312.ttf',
    role: 'fallback',
    aliases: ['ofdbox-hei', '黑体', 'SimHei', 'Heiti', 'Microsoft YaHei', '微软雅黑']
  },
  {
    id: 'kai',
    file: 'fonts/ofdbox-kai-gb2312.ttf',
    role: 'fallback',
    aliases: ['ofdbox-kai', '楷体', 'KaiTi', 'STKaiti', 'KaiTi_GB2312']
  },
  {
    id: 'song',
    file: 'fonts/ofdbox-song-gb2312.ttf',
    role: 'fallback',
    // The engine treats the face whose registered name contains "song" as the fallback.
    aliases: ['ofdbox-song', '宋体', 'SimSun', 'STSong', 'Songti SC', 'FangSong', '仿宋']
  },
  {
    // Calibri and Cambria set the line height of most Word documents. Carlito carries the
    // same metrics under the SIL OFL, so substituting it keeps the lines where Word put
    // them; a CJK face would make every line about 15% taller.
    id: 'latin',
    file: 'fonts/ofdbox-latin.ttf',
    role: 'face',
    aliases: ['ofdbox-latin', 'Carlito', 'Calibri', 'Caladea', 'Cambria']
  },
  {
    // Forms and invoices set Latin runs in Courier New and rely on its 0.6 em advance;
    // substituting a proportional CJK face makes those glyphs overflow and clip.
    id: 'mono',
    file: 'fonts/ofdbox-mono.ttf',
    role: 'face',
    aliases: ['ofdbox-mono', 'Courier New', 'Courier', 'Consolas', 'Menlo', 'Monaco', 'monospace']
  }
];

/** Subset of the Local Font Access API (`queryLocalFonts`). */
interface LocalFontData {
  family: string;
  fullName: string;
  postscriptName: string;
  style: string;
  blob(): Promise<Blob>;
}

interface LocalFontWindow {
  queryLocalFonts?: () => Promise<LocalFontData[]>;
}

/** Whether this browser can read the fonts installed on the machine. */
export function hasLocalFontAccess(): boolean {
  return typeof (window as LocalFontWindow).queryLocalFonts === 'function';
}

let localFonts: Promise<LocalFontData[]> | null = null;

/**
 * Starts the local font query, which the browser only allows during a user gesture.
 *
 * Call it first thing in the handler that opens a document; the list is reused for the rest of
 * the session and a denial simply yields an empty list.
 */
export function primeLocalFonts(): void {
  if (localFonts || !hasLocalFontAccess()) return;
  localFonts = (window as LocalFontWindow).queryLocalFonts!().catch(() => []);
}

/** Bytes of a locally installed face, or null when the machine does not have it. */
async function localFaceBytes(face: ShippedFace): Promise<ArrayBuffer | null> {
  if (!localFonts) return null;
  const fonts = await localFonts;
  if (fonts.length === 0) return null;
  const wanted = new Set(face.aliases.map((alias) => alias.toLowerCase()));
  const hit = fonts.find(
    (font) =>
      wanted.has(font.family.toLowerCase()) ||
      wanted.has(font.fullName.toLowerCase()) ||
      wanted.has(font.postscriptName.toLowerCase())
  );
  if (!hit) return null;
  try {
    return await (await hit.blob()).arrayBuffer();
  } catch {
    return null;
  }
}

let loading: Promise<DocInfo | undefined> | null = null;
let loadingFallback: Promise<DocInfo | undefined> | null = null;

/**
 * Whether opening this file can need local faces.
 *
 * Every supported format can reference a CJK font it does not embed - OFD packages often
 * expect the reader to provide 宋体/黑体/楷体, and PDFs may omit one.
 */
export function needsCjkFonts(fileName: string): boolean {
  return /\.(ofd|pdf|docx|pptx|md|markdown)$/i.test(fileName);
}

/**
 * Registers the faces the document needs, once per page load.
 *
 * Locally installed faces are registered immediately; the rest are downloaded and reported
 * through `onProgress`. `options.only === 'fallback'` loads just the 宋体 face, which is what
 * the engine uses when a document asks for a family nobody provides.
 */
export function ensureCjkFonts(
  port: ReaderPort,
  onProgress?: (loaded: number, total: number) => void,
  options?: { only?: 'fallback' }
): Promise<DocInfo | undefined> {   // the document metadata after the faces were applied
  const install = port.setFonts;
  if (!install) return Promise.resolve(undefined);
  const fallbackOnly = options?.only === 'fallback';
  const cached = fallbackOnly ? loadingFallback : loading;
  if (cached) return cached;

  // core = the CJK fallback plus the Latin face a form may need.
  const faces = fallbackOnly
    ? FACES.filter((face) => face.role === 'face' || face.id === 'song')
    : FACES;
  const base = import.meta.env.BASE_URL || './';

  const promise = (async () => {
    const fromDisk: { name: string; bytes: ArrayBuffer }[] = [];
    const toFetch: ShippedFace[] = [];
    for (const face of faces) {
      const bytes = await localFaceBytes(face);
      if (bytes) fromDisk.push({ name: face.aliases.join("\n"), bytes });
      else toFetch.push(face);
    }
    // Apply on the open document when the shell allows it; otherwise the caller has to reopen.
    // The result carries the document metadata a re-layout produced: flow formats get laid out
    // again once the faces exist, and their page count can change.
    let lastInfo: DocInfo | undefined;
    const apply = async (faces: { name: string; bytes: ArrayBuffer }[]) => {
      if (port.applyFonts) lastInfo = port.applyFonts(faces).info ?? undefined;
      else await install.call(port, faces);
    };
    if (fromDisk.length > 0) await apply(fromDisk);
    if (toFetch.length === 0) return;

    const responses = await Promise.all(
      toFetch.map(async (face) => {
        const response = await fetch(`${base}${face.file}`);
        if (!response.ok) throw new Error(`font ${face.file}: HTTP ${response.status}`);
        return { name: face.aliases.join("\n"), response };
      })
    );
    const total = responses.reduce(
      (sum, entry) => sum + (Number(entry.response.headers.get('content-length')) || 0),
      0
    );
    let loaded = 0;
    const fonts = await Promise.all(
      responses.map(async (entry) => {
        // Streamed so the open flow can show how much of the few megabytes has arrived.
        const reader = entry.response.body?.getReader();
        if (!reader) {
          const bytes = await entry.response.arrayBuffer();
          loaded += bytes.byteLength;
          onProgress?.(loaded, total || loaded);
          return { name: entry.name, bytes };
        }
        const chunks: Uint8Array[] = [];
        let own = 0;
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!value) continue;
          chunks.push(value);
          own += value.length;
          loaded += value.length;
          onProgress?.(loaded, total);
        }
        const bytes = new Uint8Array(own);
        let offset = 0;
        for (const chunk of chunks) {
          bytes.set(chunk, offset);
          offset += chunk.length;
        }
        return { name: entry.name, bytes: bytes.buffer as ArrayBuffer };
      })
    );
    await apply(fonts);
    return lastInfo;
  })().catch((error: unknown) => {
    if (fallbackOnly) loadingFallback = null;
    else loading = null;
    throw error;
  });

  if (fallbackOnly) loadingFallback = promise;
  else loading = promise;
  return promise;
}

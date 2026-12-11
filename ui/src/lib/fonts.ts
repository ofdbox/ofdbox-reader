/**
 * Lazy CJK font loading.
 *
 * Only documents that need local faces (DOCX, Markdown, and OFD/PDF without embedded fonts)
 * pay for the ~8.4 MB of GB2312 subsets; the files live in `ui/public/fonts/` and are fetched
 * on first use, never bundled into the wasm or the JS entry.
 */

import type { ReaderPort } from './port';

/** Faces shipped with the app (Google Noto GB2312 subsets, SIL OFL 1.1, see fonts/OFL.txt). */
const FACES: { name: string; file: string }[] = [
  { name: 'ofdbox-hei-gb2312.ttf', file: 'fonts/ofdbox-hei-gb2312.ttf' },
  { name: 'ofdbox-kai-gb2312.ttf', file: 'fonts/ofdbox-kai-gb2312.ttf' },
  { name: 'ofdbox-song-gb2312.ttf', file: 'fonts/ofdbox-song-gb2312.ttf' }
];

let loading: Promise<void> | null = null;

/**
 * Whether opening this file can need local faces.
 *
 * Every supported format can reference a CJK font it does not embed - OFD packages often
 * expect the reader to provide 宋体/黑体/楷体, and PDFs may omit one - so all of them ask for
 * the bundled faces. The fetch happens once per page load and is cached by the browser.
 */
export function needsCjkFonts(fileName: string): boolean {
  return /\.(ofd|pdf|docx|md|markdown)$/i.test(fileName);
}

/** Load and register the bundled faces once per page/worker. */
export function ensureCjkFonts(
  port: ReaderPort,
  onProgress?: (loaded: number, total: number) => void
): Promise<void> {
  const install = port.setFonts;
  if (!install) return Promise.resolve();
  if (loading) return loading;
  loading = (async () => {
    const base = import.meta.env.BASE_URL || './';
    const responses = await Promise.all(
      FACES.map(async (face) => {
        const response = await fetch(`${base}${face.file}`);
        if (!response.ok) throw new Error(`font ${face.file}: HTTP ${response.status}`);
        return { name: face.name, response };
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
    await install.call(port, fonts);
  })().catch((error: unknown) => {
    loading = null;
    throw error;
  });
  return loading;
}

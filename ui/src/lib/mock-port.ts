/**
 * Mock engine port: draws synthetic pages with Canvas 2D.
 *
 * Purpose: build and review the reader UI (layout, tile mounting, zoom, sheets)
 * before the wasm/native ports exist. It implements the exact same contract as
 * the real ports and the same tile geometry, so switching to the wasm port only
 * changes one line in `App.svelte`.
 */

import { TILE_PX, dpiBucket, pageDeviceSize, tileSize } from './geometry';
import type { PageSize } from './geometry';
import { PortError } from './port';
import { strings } from './strings';
import type {
  AttachmentInfo,
  DocInfo,
  OpenInput,
  OutlineItem,
  ReaderPort,
  SearchHit,
  SelectionResult,
  TextPosition,
  ThumbnailInput,
  TileKey
} from './port';

const PAGE_COUNT = 48;
const A4: PageSize = [210, 297];

/** Body copy reused from the design mock. */
const SECTIONS: { title: string; body: string }[] = [
  {
    title: '一、统一版式格式标准',
    body:
      '各部门新增电子文件应统一采用 OFD 版式格式存储，确保版面、字体与签章信息在任意终端上呈现一致。' +
      '存量文件按年度分批转换，转换结果需经过版式一致性抽检。'
  },
  {
    title: '二、加强签章与验签管理',
    body:
      '涉及签章的电子文件，应使用符合 GM/T 0031 的安全电子签章，并在归档前完成完整性与有效性校验。' +
      '验签结果应随文件一并留存，便于后续追溯。'
  },
  {
    title: '三、做好系统对接与培训',
    body:
      '信息中心负责阅读器与业务系统的对接，并组织不少于两次专题培训，确保相关岗位人员熟练使用。' +
      '各部门应指定一名联络人负责问题反馈。'
  }
];

const OUTLINE: OutlineItem[] = [
  { title: '关于推进电子文件版式化工作的通知', page: 0, depth: 0 },
  { title: '一、统一版式格式标准', page: 0, depth: 1 },
  { title: '二、加强签章与验签管理', page: 1, depth: 1 },
  { title: '三、做好系统对接与培训', page: 2, depth: 1 },
  { title: '附件一：版式化改造实施进度表', page: 11, depth: 1 },
  { title: '附件二：常见问题解答', page: 17, depth: 1 },
  { title: '附件三：培训教材目录', page: 32, depth: 1 }
];

const HITS: { page: number; count: number; snippet: string }[] = [
  { page: 11, count: 5, snippet: '各部门新增电子文件应统一采用 OFD 版式格式，确保版面与字体一致…' },
  { page: 17, count: 3, snippet: '关于电子文件版式一致性要求的补充说明：转换后的文件需再次校验…' },
  { page: 26, count: 2, snippet: '附件三：版式化改造实施进度表，按季度更新版式抽查结果…' },
  { page: 32, count: 2, snippet: '培训教材：版式文档阅读器使用指南，覆盖打开、检索与导出…' }
];

export class MockPort implements ReaderPort {
  readonly kind = 'mock' as const;

  private opened = false;
  private pageCanvases = new Map<string, HTMLCanvasElement>();

  async open(input: OpenInput): Promise<DocInfo> {
    if (!input.bytes || input.bytes.byteLength === 0) {
      throw new PortError(strings.emptyFile, 'format');
    }
    // Simulate a locked document so the password flow can be exercised without a real
    // encrypted sample: any name containing 加密/secret/locked asks for the password 1234.
    if (/加密|secret|locked/i.test(input.name) && input.password !== '1234') {
      throw input.password
        ? new PortError(strings.wrongPassword, 'password-invalid')
        : new PortError(strings.passwordRequired, 'password');
    }
    this.opened = true;
    this.pageCanvases.clear();
    return {
      name: input.name,
      pageCount: PAGE_COUNT,
      pageSizesMm: Array.from({ length: PAGE_COUNT }, () => A4),
      outline: OUTLINE,
      hasMissingFonts: false,
      encrypted: false
    };
  }

  async tile(key: TileKey): Promise<ImageBitmap> {
    this.assertOpen();
    const canvas = this.pageCanvas(key.page, key.dpi);
    const [w, h] = tileSize([canvas.width, canvas.height], key.col, key.row);
    return createImageBitmap(canvas, key.col * TILE_PX, key.row * TILE_PX, w, h);
  }

  async thumbnail({ page, widthPx }: ThumbnailInput): Promise<ImageBitmap> {
    this.assertOpen();
    const dpi = Math.min(96, Math.max(8, (widthPx * 25.4) / A4[0]));
    const canvas = this.pageCanvas(page, dpi);
    return createImageBitmap(canvas);
  }

  async search(query: string): Promise<SearchHit[]> {
    this.assertOpen();
    const q = query.trim();
    if (!q) return [];
    return HITS.map((hit) => ({
      page: hit.page,
      count: hit.count,
      snippet: hit.snippet,
      rectsMm: [
        [24, 120, 60, 8],
        [24, 132, 40, 8]
      ] as [number, number, number, number][]
    }));
  }

  async outline(): Promise<OutlineItem[]> {
    this.assertOpen();
    return OUTLINE;
  }

  async attachments(): Promise<AttachmentInfo[]> {
    this.assertOpen();
    return [];
  }

  async saveAttachment(_id: number, _name: string): Promise<boolean> {
    this.assertOpen();
    return false;
  }

  /** Synthetic text layer: 30 lines of 20 characters, 8 mm apart. */
  async hitTest(page: number, xMm: number, yMm: number): Promise<TextPosition | null> {
    this.assertOpen();
    const line = Math.floor((yMm - 40) / 8);
    if (line < 0 || line >= 30) return null;
    const column = Math.max(0, Math.min(19, Math.floor(xMm / 4)));
    return { page, item: line, charOffset: column };
  }

  async selection(anchor: TextPosition, focus: TextPosition): Promise<SelectionResult> {
    this.assertOpen();
    if (anchor.page !== focus.page) {
      return { text: '', rects: [] };
    }
    const line = (index: number) => `第 ${index + 1} 行示例文字内容。`;
    const [start, end] = anchor.item <= focus.item ? [anchor, focus] : [focus, anchor];
    const text: string[] = [];
    const rects: [number, number, number, number][] = [];
    for (let item = start.item; item <= end.item; item += 1) {
      const content = line(item);
      const from = item === start.item ? Math.min(start.charOffset, content.length - 1) : 0;
      const to = item === end.item ? Math.min(end.charOffset + 1, content.length) : content.length;
      text.push(content.slice(from, to));
      rects.push([from * 4, 40 + item * 8, (to - from) * 4, 6]);
    }
    return { text: text.join('\n'), rects: [{ page: anchor.page, rects }] };
  }

  async close(): Promise<void> {
    this.opened = false;
    this.pageCanvases.clear();
  }

  private assertOpen(): void {
    if (!this.opened) throw new PortError(strings.documentNotOpened, 'engine');
  }

  /** Render (and cache) the whole page at `dpi`, in page millimetre coordinates. */
  private pageCanvas(page: number, dpi: number): HTMLCanvasElement {
    const bucket = dpiBucket(dpi);
    const cacheKey = `${page}@${bucket}`;
    const cached = this.pageCanvases.get(cacheKey);
    if (cached) return cached;

    const [w, h] = pageDeviceSize(A4, bucket);
    const canvas = document.createElement('canvas');
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new PortError('Canvas is unavailable', 'unsupported');

    const scale = bucket / 25.4; // px per mm
    ctx.scale(scale, scale);
    this.paintPage(ctx, page);

    if (this.pageCanvases.size >= 4) {
      const oldest = this.pageCanvases.keys().next().value;
      if (oldest !== undefined) this.pageCanvases.delete(oldest);
    }
    this.pageCanvases.set(cacheKey, canvas);
    return canvas;
  }

  /** Draw one A4 page in millimetres, so the same code is crisp at any DPI. */
  private paintPage(ctx: CanvasRenderingContext2D, page: number): void {
    const [wmm, hmm] = A4;
    ctx.fillStyle = '#ffffff';
    ctx.fillRect(0, 0, wmm, hmm);
    ctx.textBaseline = 'top';

    const margin = 22;
    const contentW = wmm - margin * 2;

    if (page === 0) {
      ctx.fillStyle = '#b04a3d';
      this.centered(ctx, '国家版式文档标准编制组文件', 9.6, 26, contentW, margin, 700);
      ctx.fillStyle = '#b04a3d';
      ctx.fillRect(margin + 18, 40, contentW - 36, 0.6);
      ctx.fillStyle = '#3a4049';
      this.centered(ctx, '版标〔2026〕18 号', 4.2, 46, contentW, margin, 400);
      ctx.fillStyle = '#1d2026';
      this.centered(ctx, '关于推进电子文件版式化工作的通知', 10.2, 60, contentW, margin, 700);
      ctx.fillStyle = '#3a4049';
      this.paragraph(ctx, '各有关单位：', 8.2, margin, 4.1, contentW, 400);
      this.paragraph(
        ctx,
        '为贯彻落实《电子文件存储与交换格式 版式文档》（GB/T 33190—2016），提升电子文件在归档、流转与长期保存中的版式一致性，现就推进版式化工作有关事项通知如下：',
        5,
        margin,
        4.1,
        contentW,
        400
      );
      let y = 5 + 4.1 * 3;
      for (const section of SECTIONS) {
        ctx.fillStyle = '#1d2026';
        this.paragraph(ctx, section.title, y, margin, 4.6, contentW, 700);
        y += 4.6 * 1.9;
        ctx.fillStyle = '#3a4049';
        const lines = this.wrap(ctx, section.body, contentW, 4.1);
        this.paragraph(ctx, section.body, y, margin, 4.1, contentW, 400);
        y += lines.length * 4.1 * 1.75 + 3.4;
      }
      ctx.fillStyle = '#6b7280';
      this.centered(ctx, '国家版式文档标准编制组', 4, hmm - 34, contentW, margin, 400);
      this.centered(ctx, '2026 年 11 月 4 日', 4, hmm - 27, contentW, margin, 400);
    } else {
      const section = SECTIONS[(page - 1) % SECTIONS.length];
      ctx.fillStyle = '#1d2026';
      this.paragraph(ctx, section.title, margin, margin, 6.2, contentW, 700);
      ctx.fillStyle = '#3a4049';
      const text = `${section.body} ${section.body}`;
      const lines = this.wrap(ctx, text, contentW, 4.2);
      this.paragraph(ctx, text, margin + 14, margin, 4.2, contentW, 400);
      let y = margin + 14 + lines.length * 4.2 * 1.8 + 6;
      // Text-like filler so zooming shows real glyph shaping.
      for (let block = 0; block < 4 && y < hmm - 34; block += 1) {
        const filler = this.wrap(ctx, text.slice(0, 120), contentW, 4.2);
        this.paragraph(ctx, text.slice(0, 120), y, margin, 4.2, contentW, 400);
        y += filler.length * 4.2 * 1.8 + 4;
      }
      ctx.fillStyle = '#8b94a3';
      this.centered(ctx, `第 ${page + 1} 页 / 共 ${PAGE_COUNT} 页`, 3.6, hmm - 18, contentW, margin, 400);
    }
  }

  private centered(
    ctx: CanvasRenderingContext2D,
    text: string,
    sizeMm: number,
    yMm: number,
    widthMm: number,
    xMm: number,
    weight: number
  ): void {
    ctx.font = `${weight} ${sizeMm}mm "Noto Sans SC", "PingFang SC", "Microsoft YaHei", sans-serif`;
    ctx.textAlign = 'center';
    ctx.fillText(text, xMm + widthMm / 2, yMm);
    ctx.textAlign = 'left';
  }

  private paragraph(
    ctx: CanvasRenderingContext2D,
    text: string,
    yMm: number,
    xMm: number,
    sizeMm: number,
    widthMm: number,
    weight: number
  ): void {
    ctx.font = `${weight} ${sizeMm}mm "Noto Sans SC", "PingFang SC", "Microsoft YaHei", sans-serif`;
    ctx.textAlign = 'left';
    const lines = this.wrap(ctx, text, widthMm, sizeMm);
    lines.forEach((line, index) => {
      ctx.fillText(line, xMm, yMm + index * sizeMm * 1.8);
    });
  }

  private wrap(
    ctx: CanvasRenderingContext2D,
    text: string,
    widthMm: number,
    sizeMm: number
  ): string[] {
    ctx.font = `400 ${sizeMm}mm "Noto Sans SC", "PingFang SC", "Microsoft YaHei", sans-serif`;
    const lines: string[] = [];
    let current = '';
    for (const char of text) {
      const next = current + char;
      if (ctx.measureText(next).width > widthMm && current) {
        lines.push(current);
        current = char;
      } else {
        current = next;
      }
    }
    if (current) lines.push(current);
    return lines;
  }
}

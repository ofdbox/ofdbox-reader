/**
 * Reader UI localization. The dictionaries live in this rune-aware module; the reactive
 * `strings` proxy follows the active locale so components can keep reading `strings.*`.
 */
const LOCALE_KEY = 'ofdbox.reader.locale.v1';

export type Locale = 'zh-CN' | 'en';
export type LocalePreference = 'system' | Locale;

const zhCN = {
  appName: 'OFDBox Reader',
  homeTitle: '打开一个文档开始',
  homeSubtitle: '支持 OFD 版式文档、PDF、DOCX、PPTX 与 Markdown',
  openDocument: '打开文档',
  /** Shown when neither the URI nor the document itself names the file. */
  documentFallback: '未命名文档',
  /** Shown when a recent entry points at a file the app can no longer read. */
  reopenFailed: '文件已无法访问，请重新选择',
  recent: '最近打开',
  recentDocuments: '最近文档',
  clear: '清空',
  page: '页',
  pages: (count: number) => `${count} 页`,
  pageOf: (page: number, count: number) => `${page} / ${count}`,
  pageIndicator: (page: number, count: number) => `第 ${page} / ${count} 页`,
  pageLabel: (page: number) => `第 ${page} 页`,
  outline: '目录',
  thumbnails: '缩略图',
  attachments: '附件',
  bookmarks: '书签',
  pagesTitle: '页面',
  search: '搜索',
  searchPlaceholder: '搜索文档内容',
  searchEmpty: '输入关键词开始搜索',
  searching: '搜索中…',
  matches: (count: number, pages: number) => `${count} 处匹配 · ${pages} 页`,
  noMatches: '没有匹配结果',
  hitCount: (count: number) => `${count} 处`,
  sortByPage: '按页排序',
  bookmarkEmpty: '还没有书签，点页面右下角添加',
  outlineEmpty: '该文档没有目录',
  attachmentsEmpty: '该文档没有附件',
  saveAttachment: '保存附件',
  attachmentSaved: (name: string) => `已保存附件：${name}`,
  attachmentSaveFailed: (name: string) => `保存附件失败：${name}`,
  night: '夜间',
  day: '日间',
  browse: '目录、缩略图与书签',
  readingSection: '阅读',
  documentSection: '文档',
  appSection: '应用',
  nightMode: '夜间模式',
  addBookmark: '添加书签',
  removeBookmark: '移除书签',
  bookmarkAdded: (page: number) => `已添加第 ${page} 页书签`,
  bookmarkRemoved: '已移除书签',
  items: (count: number) => `${count} 个`,
  fileInfo: '文件信息',
  fileName: '文件名',
  format: '格式',
  pageCount: '页数',
  pageSize: '页面尺寸',
  encrypted: '文档加密',
  yes: '是',
  no: '否',
  sourcePath: '来源',
  unavailableOnWeb: '该功能在 Tauri 打包版可用',
  share: '分享',
  export: '导出',
  settings: '设置',
  more: '更多',
  open: '打开',
  interfaceMode: '界面模式',
  interfaceAuto: '自动',
  interfaceDesktop: '电脑版',
  interfaceMobile: '手机版',
  interfaceModeNote: '自动按浏览器报告的设备类型选择；手机浏览器开启“桌面版网站”时会显示电脑版。',
  language: '语言',
  languageSystem: '跟随系统',
  languageChinese: '简体中文',
  languageEnglish: 'English',
  languageNote: '界面语言，切换后立即生效。',
  theme: '主题',
  themeLight: '浅色',
  themeDark: '深色',
  memory: '内存策略',
  memoryLow: '低内存',
  memoryBalanced: '均衡',
  memoryFast: '高性能',
  memoryNote: '移动端默认 32 MB 页面缓存 / 96 MB 图像预算 / 32 MB 瓦片缓存。',
  about: '关于',
  aboutNote: '版式文档阅读器，支持 OFD / PDF / DOCX / PPTX / Markdown。',
  engine: '引擎',
  engineMock: '模拟引擎（未接 wasm）',
  engineNote: '接入 wasm 端口后此处显示后端、缓存与解析耗时。',
  close: '关闭',
  back: '返回',
  loadFailed: '打开失败',
  passwordTitle: '需要密码',
  passwordHint: '该文档已加密，请输入打开密码',
  passwordConfirm: '打开',
  passwordCancel: '取消',
  passwordWrong: '密码不正确，请重试',
  preview: '预览',
  searchHint: '在文档中查找',
  minimize: '最小化',
  maximize: '最大化',
  tileRendering: '瓷砖渲染',
  tileImage: '图像',
  tileCanvas: '画布',
  tileRenderingNote: '图像模式交给系统图像管线解码；画布模式的位图由阅读器自己持有，换文档即释放。两者都不写磁盘缓存。',
  readingMode: '阅读模式',
  continuous: '连续',
  continuousScroll: '连续滚动',
  singlePage: '单页',
  readingModeNote: '连续滚动为默认；单页模式一屏一页，可用底部页码切换。',
  previousPage: '上一页',
  nextPage: '下一页',
  zoomIn: '放大',
  zoomOut: '缩小',
  fullscreen: '全屏',
  fitShort: '适配',
  fitWidth: '适配宽度',
  fitPage: '适配页面',
  fitActual: '实际大小 (100%)',
  fitCustom: '自定义',
  engineGpu: 'GPU 光栅化',
  engineCpu: 'CPU 光栅化',
  pointerTool: '指针',
  handTool: '抓手（拖动平移）',
  help: '帮助',
  keyboardHelp: '←/→ 翻页 · +/- 缩放 · Home/End 首末页',
  collapsePanel: '收起面板',
  documentNotOpen: '未打开文档',
  panTool: '平移工具',
  selectTool: '选择工具',
  renderSettings: '渲染设置',
  renderSettingsHint: '压缩级别立即生效；渲染后端在下一次打开文档时生效',
  compressionTitle: '压缩级别',
  compressionOff: '关闭压缩',
  compressionOffHint: '兼容性最好，绘制最慢',
  compressionSafe: '安全（默认）',
  compressionSafeHint: '合并不相交图形，像素一致',
  compressionBalanced: '均衡',
  compressionBalancedHint: '额外合并裁剪刀，速度更快',
  compressionAggressive: '激进',
  compressionAggressiveHint: '合并相邻文本，速度最快',
  renderBackend: '渲染后端',
  backendGpu: 'GPU 硬件渲染',
  backendCpu: 'CPU 软件渲染',
  interfaceTheme: '界面主题',
  renderSettingsNote: '压缩级别会重建场景缓存并立即重新渲染当前页面；渲染后端在下一次打开文档时生效。',
  resetDefaults: '恢复默认',
  cancel: '取消',
  saveRerender: '保存并重新渲染',
  renderUnsupported: '当前引擎不支持渲染设置',
  renderCpuOnly: '该引擎仅支持 CPU 渲染',
  renderApplyFailed: '渲染设置未能应用',
  missingFonts: (names: string[]) =>
    `缺少字体：${names.slice(0, 3).join('、')}${names.length > 3 ? ' 等' : ''}`,
  loading: '加载中…',
  loadFallbackFonts: '加载替代字体',
  ignore: '忽略',
  selectedChars: (count: number) => `已选 ${count} 字`,
  copy: '复制',
  cancelSelection: '取消选择',
  copiedChars: (count: number) => `已复制 ${count} 个字符`,
  copyFailed: '复制失败',
  opening: '打开中…',
  openingDocument: '正在打开文档…',
  waitingForPicker: '等待选择文件…',
  noFilePicked: '没有选择文件',
  filePickedReading: '已选择，正在读取…',
  fontProgressPercent: (percent: number) => `加载字体 ${percent}%`,
  fontProgressSize: (mb: string) => `加载字体 ${mb} MB`,
  fontLoadFailed: '字体加载失败，排版可能不完整',
  parsingDocument: '解析文档…',
  readingFile: '读取文件…',
  openingExternalFile: '正在打开外部文件…',
  documentListAria: '文档列表与拖放区',
  loadingEngine: '正在加载引擎…',
  engineProgress: (loaded: string, total: string) => `正在加载引擎 ${loaded} / ${total} MB`,
  engineProgressUnknown: (loaded: string) => `正在加载引擎 ${loaded} MB`,
  starting: '正在启动…',
  openFailed: '打开失败',
  readFileFailed: '无法读取文件',
  engineError: '引擎错误',
  pickerNoResult: '选择器没有返回结果',
  pickerNoResponse: '选择器没有响应，请重试',
  pickerNoResultRetry: '选择器没有返回结果，请再试一次',
  tileRequestTimeout: '瓦片请求超时',
  tileRequestFailed: (status: number) => `像素请求失败 (${status})`,
  tileDataIncomplete: '瓦片数据不完整',
  openFromBytesUnsupported: '原生壳不支持从字节打开，请使用文件选择器',
  allFilesFilter: '全部文件',
  documentsFilter: '文档',
  dateToday: (time: string) => `今天 ${time}`,
  dateYesterday: (time: string) => `昨天 ${time}`,
  dateMonthDay: (month: number, day: number) => `${month}月${day}日`,
  emptyFile: '文件为空或无法读取',
  wrongPassword: '密码不正确',
  passwordRequired: '需要打开密码',
  documentNotOpened: '尚未打开文档'
};

export type Strings = typeof zhCN;

const EN_MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

const en: Strings = {
  appName: 'OFDBox Reader',
  homeTitle: 'Open a document to get started',
  homeSubtitle: 'Supports OFD, PDF, DOCX, PPTX and Markdown',
  openDocument: 'Open document',
  documentFallback: 'Untitled document',
  reopenFailed: 'The file is no longer accessible. Please select it again.',
  recent: 'Recent',
  recentDocuments: 'Recent documents',
  clear: 'Clear',
  page: 'page',
  pages: (count) => `${count} ${count === 1 ? 'page' : 'pages'}`,
  pageOf: (page, count) => `${page} / ${count}`,
  pageIndicator: (page, count) => `Page ${page} / ${count}`,
  pageLabel: (page) => `Page ${page}`,
  outline: 'Outline',
  thumbnails: 'Thumbnails',
  attachments: 'Attachments',
  bookmarks: 'Bookmarks',
  pagesTitle: 'Pages',
  search: 'Search',
  searchPlaceholder: 'Search document',
  searchEmpty: 'Type a keyword to start searching',
  searching: 'Searching…',
  matches: (count, pages) =>
    `${count} ${count === 1 ? 'match' : 'matches'} · ${pages} ${pages === 1 ? 'page' : 'pages'}`,
  noMatches: 'No matches',
  hitCount: (count) => `${count} ${count === 1 ? 'match' : 'matches'}`,
  sortByPage: 'Sort by page',
  bookmarkEmpty: 'No bookmarks yet. Tap the lower-right corner of a page to add one.',
  outlineEmpty: 'This document has no outline',
  attachmentsEmpty: 'This document has no attachments',
  saveAttachment: 'Save attachment',
  attachmentSaved: (name) => `Saved attachment: ${name}`,
  attachmentSaveFailed: (name) => `Failed to save attachment: ${name}`,
  night: 'Night',
  day: 'Day',
  browse: 'Contents, thumbnails and bookmarks',
  readingSection: 'Reading',
  documentSection: 'Document',
  appSection: 'App',
  nightMode: 'Night mode',
  addBookmark: 'Add bookmark',
  removeBookmark: 'Remove bookmark',
  bookmarkAdded: (page) => `Bookmark added on page ${page}`,
  bookmarkRemoved: 'Bookmark removed',
  items: (count) => `${count} ${count === 1 ? 'item' : 'items'}`,
  fileInfo: 'File info',
  fileName: 'File name',
  format: 'Format',
  pageCount: 'Pages',
  pageSize: 'Page size',
  encrypted: 'Encrypted',
  yes: 'Yes',
  no: 'No',
  sourcePath: 'Source',
  unavailableOnWeb: 'This feature is available in the packaged Tauri app',
  share: 'Share',
  export: 'Export',
  settings: 'Settings',
  more: 'More',
  open: 'Open',
  interfaceMode: 'Interface mode',
  interfaceAuto: 'Auto',
  interfaceDesktop: 'Desktop',
  interfaceMobile: 'Mobile',
  interfaceModeNote:
    'Auto follows the device type reported by the browser. A phone browser with “Desktop site” enabled shows the desktop interface.',
  language: 'Language',
  languageSystem: 'System',
  languageChinese: '简体中文',
  languageEnglish: 'English',
  languageNote: 'Interface language. Changes apply immediately.',
  theme: 'Theme',
  themeLight: 'Light',
  themeDark: 'Dark',
  memory: 'Memory policy',
  memoryLow: 'Low memory',
  memoryBalanced: 'Balanced',
  memoryFast: 'High performance',
  memoryNote: 'Mobile defaults: 32 MB page cache / 96 MB image budget / 32 MB tile cache.',
  about: 'About',
  aboutNote: 'A fixed-layout document reader for OFD, PDF, DOCX, PPTX and Markdown.',
  engine: 'Engine',
  engineMock: 'Mock engine (wasm not connected)',
  engineNote: 'Backend, cache and parse timings appear here once the wasm port is connected.',
  close: 'Close',
  back: 'Back',
  loadFailed: 'Failed to open',
  passwordTitle: 'Password required',
  passwordHint: 'This document is encrypted. Enter the password to open it.',
  passwordConfirm: 'Open',
  passwordCancel: 'Cancel',
  passwordWrong: 'Incorrect password. Please try again.',
  preview: 'Preview',
  searchHint: 'Find in document',
  minimize: 'Minimize',
  maximize: 'Maximize',
  tileRendering: 'Tile rendering',
  tileImage: 'Image',
  tileCanvas: 'Canvas',
  tileRenderingNote:
    'Image mode uses the system image pipeline for decoding; canvas mode keeps bitmaps owned by the reader and releases them when the document changes. Neither writes a disk cache.',
  readingMode: 'Reading mode',
  continuous: 'Continuous',
  continuousScroll: 'Continuous scroll',
  singlePage: 'Single page',
  readingModeNote:
    'Continuous scrolling is the default; single-page mode shows one page at a time and can be navigated with the page control.',
  previousPage: 'Previous page',
  nextPage: 'Next page',
  zoomIn: 'Zoom in',
  zoomOut: 'Zoom out',
  fullscreen: 'Fullscreen',
  fitShort: 'Fit',
  fitWidth: 'Fit width',
  fitPage: 'Fit page',
  fitActual: 'Actual size (100%)',
  fitCustom: 'Custom',
  engineGpu: 'GPU rasterization',
  engineCpu: 'CPU rasterization',
  pointerTool: 'Pointer',
  handTool: 'Hand (drag to pan)',
  help: 'Help',
  keyboardHelp: '←/→ pages · +/- zoom · Home/End first/last page',
  collapsePanel: 'Collapse panel',
  documentNotOpen: 'No document open',
  panTool: 'Pan tool',
  selectTool: 'Select tool',
  renderSettings: 'Render settings',
  renderSettingsHint: 'Compression applies immediately; the render backend takes effect the next time a document is opened',
  compressionTitle: 'Compression level',
  compressionOff: 'Off',
  compressionOffHint: 'Best compatibility, slowest drawing',
  compressionSafe: 'Safe (default)',
  compressionSafeHint: 'Merges non-overlapping shapes with identical pixels',
  compressionBalanced: 'Balanced',
  compressionBalancedHint: 'Also merges clip paths for faster drawing',
  compressionAggressive: 'Aggressive',
  compressionAggressiveHint: 'Merges adjacent text for the fastest drawing',
  renderBackend: 'Render backend',
  backendGpu: 'GPU hardware rendering',
  backendCpu: 'CPU software rendering',
  interfaceTheme: 'Interface theme',
  renderSettingsNote:
    'Compression rebuilds the scene cache and re-renders the current page immediately; the render backend takes effect the next time a document is opened.',
  resetDefaults: 'Reset defaults',
  cancel: 'Cancel',
  saveRerender: 'Save and re-render',
  renderUnsupported: 'The current engine does not support render settings',
  renderCpuOnly: 'This engine only supports CPU rendering',
  renderApplyFailed: 'Render settings could not be applied',
  missingFonts: (names) =>
    `Missing fonts: ${names.slice(0, 3).join(', ')}${names.length > 3 ? ', etc.' : ''}`,
  loading: 'Loading…',
  loadFallbackFonts: 'Load fallback fonts',
  ignore: 'Dismiss',
  selectedChars: (count) => `${count} selected`,
  copy: 'Copy',
  cancelSelection: 'Clear selection',
  copiedChars: (count) => `Copied ${count} ${count === 1 ? 'character' : 'characters'}`,
  copyFailed: 'Copy failed',
  opening: 'Opening…',
  openingDocument: 'Opening document…',
  waitingForPicker: 'Waiting for a file…',
  noFilePicked: 'No file selected',
  filePickedReading: 'Selected. Reading…',
  fontProgressPercent: (percent) => `Loading fonts ${percent}%`,
  fontProgressSize: (mb) => `Loading fonts ${mb} MB`,
  fontLoadFailed: 'Font loading failed; layout may be incomplete',
  parsingDocument: 'Parsing document…',
  readingFile: 'Reading file…',
  openingExternalFile: 'Opening external file…',
  documentListAria: 'Document list and drop area',
  loadingEngine: 'Loading engine…',
  engineProgress: (loaded, total) => `Loading engine ${loaded} / ${total} MB`,
  engineProgressUnknown: (loaded) => `Loading engine ${loaded} MB`,
  starting: 'Starting…',
  openFailed: 'Failed to open',
  readFileFailed: 'Unable to read file',
  engineError: 'Engine error',
  pickerNoResult: 'The picker returned no result',
  pickerNoResponse: 'The picker is not responding. Try again.',
  pickerNoResultRetry: 'The picker returned no result. Please try again.',
  tileRequestTimeout: 'Tile request timed out',
  tileRequestFailed: (status) => `Tile request failed (${status})`,
  tileDataIncomplete: 'Tile data is incomplete',
  openFromBytesUnsupported: 'The native shell cannot open raw bytes; use the file picker.',
  allFilesFilter: 'All files',
  documentsFilter: 'Documents',
  dateToday: (time) => `Today ${time}`,
  dateYesterday: (time) => `Yesterday ${time}`,
  dateMonthDay: (month, day) => `${EN_MONTHS[month - 1] ?? month} ${day}`,
  emptyFile: 'The file is empty or unreadable',
  wrongPassword: 'Incorrect password',
  passwordRequired: 'Password required to open',
  documentNotOpened: 'No document is open'
};

const dictionaries: Record<Locale, Strings> = {
  'zh-CN': zhCN,
  en
};

function isLocale(value: string): value is Locale {
  return value === 'zh-CN' || value === 'en';
}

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
  const candidates = languages.length > 0 ? languages : navigator.language ? [navigator.language] : [];
  for (const language of candidates) {
    const lower = language.toLowerCase();
    if (lower.startsWith('zh')) return 'zh-CN';
    if (lower.startsWith('en')) return 'en';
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

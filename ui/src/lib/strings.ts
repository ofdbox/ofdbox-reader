/**
 * Reader UI strings. The product language is Chinese; keep every label here so a
 * future locale pass is mechanical (see `docs/mobile-web-stack.md` §4).
 */
export const strings = {
  appName: 'OFDBox Reader',
  homeTitle: '打开一个文档开始',
  homeSubtitle: '支持 OFD 版式文档、PDF、DOCX 与 Markdown',
  openDocument: '打开文档',
  /** Shown when neither the URI nor the document itself names the file. */
  documentFallback: '未命名文档',
  /** Shown when a recent entry points at a file the app can no longer read. */
  reopenFailed: '文件已无法访问，请重新选择',
  recent: '最近打开',
  clear: '清空',
  page: '页',
  pages: (count: number) => `${count} 页`,
  pageOf: (page: number, count: number) => `${page} / ${count}`,
  pageIndicator: (page: number, count: number) => `第 ${page} / ${count} 页`,
  outline: '目录',
  thumbnails: '缩略图',
  bookmarks: '书签',
  search: '搜索',
  searchPlaceholder: '搜索文档内容',
  searchEmpty: '输入关键词开始搜索',
  searching: '搜索中…',
  matches: (count: number, pages: number) => `${count} 处匹配 · ${pages} 页`,
  sortByPage: '按页排序',
  bookmarkEmpty: '还没有书签，点页面右下角添加',
  outlineEmpty: '该文档没有目录',
  night: '夜间',
  day: '日间',
  share: '分享',
  export: '导出',
  settings: '设置',
  more: '更多',
  theme: '主题',
  themeLight: '浅色',
  themeDark: '深色',
  memory: '内存策略',
  memoryLow: '低内存',
  memoryBalanced: '均衡',
  memoryFast: '高性能',
  about: '关于',
  engine: '引擎',
  engineMock: '模拟引擎（未接 wasm）',
  close: '关闭',
  back: '返回',
  loadFailed: '打开失败',
  passwordTitle: '需要密码',
  passwordHint: '该文档已加密，请输入打开密码',
  passwordConfirm: '打开',
  passwordCancel: '取消',
  preview: '预览',
  searchHint: '在文档中查找'
} as const;

export type Strings = typeof strings;

# Mobile design spec (OpenPencil → implementation)

Extracted from the OpenPencil document `ofdbox-reader-desktop.op`, page
`OFDBox Reader · 移动端 UI` (`n789`), updated 2026-12-19. All frames are 390×844 pt.

Current frames:

| Frame | Node | Screen |
| --- | --- | --- |
| 移动端 · 阅读 · 沉浸态 | `n1791` | reader, chrome hidden + transient page badge |
| 移动端 · 阅读 · 工具栏显示 | `n1727` | reader, top bar + page pill visible |
| 移动端 · 左抽屉 · 缩略图 | `n1384` | reader + left navigation drawer |
| 移动端 · 更多面板 v2 | `n1609` | reader + list-style more sheet |
| 移动端 · 搜索 | `n971` | search |
| 移动端 · 首页 · 最近文档 | `n1022` | home |

The older frames (`n791` reader with persistent pill, `n855` thumbnail sheet,
`n1089` grid more sheet) remain in the document for reference only.

## Tokens

| Token | Value | Used for |
| --- | --- | --- |
| `--brand` | `#3B5BDB` | open button, current page, drawer tab, app mark |
| `--brand-soft` | `#EEF1FC` | active tab, drawer trigger, file chips, first search hit |
| `--brand-soft-2` | `#DDE3FA` | search page chip, drawer trigger hover |
| `--brand-border` | `#C6D0F5` | first search hit border |
| `--ink` | `#14171C` | primary text |
| `--ink-strong` | `#17191D` | small emphasized text |
| `--muted` | `#5A6372` | secondary text, row icons |
| `--muted-2` | `#8B94A3` | metadata, captions, section labels |
| `--bg` | `#FFFFFF` | surface |
| `--stage` | `#ECEEF2` | reader background |
| `--surface-2` | `#F7F8FA` | input, active row feedback, first recent row |
| `--hairline` | `#EDEFF3` | 1px separators |
| `--border` | `#E4E7ED` | input border, thumb border |
| `--border-2` | `#D5DAE3` | secondary border, switch track, panel edges |
| `--chevron` | `#C2C8D2` | row chevrons |
| `--scrim` | `#0B1220` @ 35% | sheet and drawer backdrop |

Radii: page 3, card 10, chip 9, icon button 10 (8 inside the pill), tab 8, primary
button 11, sheet 22, drawer 16 on its trailing corners, pill 999, app mark 8,
hero mark 18.

Shadows: drawer `6px 0 32px rgba(11,18,32,.25)`, sheet
`0 -8px 32px rgba(11,18,32,.25)`, page `0 8px 24px rgba(15,23,42,.12)`,
pill `0 6px 18px rgba(11,18,32,.15)`, hero mark `0 10px 24px rgba(59,91,219,.2)`.

Type: UI `Noto Sans SC` with `Inter` for numerals/paths.

| Role | Size / weight |
| --- | --- |
| home title | 14 / 600 |
| hero title | 18 / 700 |
| hero subtitle | 10.5 / 400 |
| section title (`最近打开`) | 12 / 600 |
| recent name | 12.5 / 500 |
| recent path | 10 / 400 (Inter) |
| recent time | 9.5 / 400 |
| reader title | 13 / 600 |
| pill page / zoom | 11 / 500 (Inter) |
| drawer doc title | 12.5 / 600 |
| tab | 12 / 600 (active) |
| thumbnail caption | 10 / 400 (current 600 brand) |
| search input | 12.5 / 400 |
| search meta | 10.5 / 400 |
| hit chip | 10 / 400 |
| hit snippet | 11.5 / 400, line-height 1.6 |
| more sheet title | 15 / 600 |
| more sheet subtitle | 10.5 / 400 |
| more section label | 11 / 600 |
| more row label | 13 / 500 |
| more row value | 10.5 / 400 |
| page toast | 12 / 600 (Inter) |

## Frame structure

### Reader chrome

```text
column (mobile-reader)
├─ [revealed] TopBar          52px + inset-top: back(36) · title(flex) · search(36) · more(36)
├─ [revealed] hairline        1px
├─ reader                    fill; background #ECEEF2
│   └─ page                  fit-width, r3, shadow-page
├─ [revealed] pill             270×46, centered, bottom 19 + inset-bottom:
│                             [sidebar] ‹ 12/48 › | − 100% +
└─ [immersive] page toast     transient, centered, bottom 19 + inset-bottom:
                              "12 / 48", 88×32, r999, #14171C @ 82%, white text
```

- Default state is **immersive**: top bar, hairline, pill and the progress strip are
  all hidden. Only the OS status bar and home indicator remain; the reader stage fills
  the shell below the top inset.
- A single tap on the page toggles both the top bar and the pill. There is **no
  auto-hide timer**: once shown, the chrome stays until the next page tap.
- The page toast appears for 1.2 s after a page change while the chrome is hidden. It
  is suppressed while the pill is visible because the pill already shows the page.
- The pill's leftmost button is the drawer trigger: 30×30, r8, `--brand-soft`
  background, `--brand` `panel-left` icon. The pill is 270 px wide on a 390 px frame.
- Pinch-to-zoom works; double-tap zoom is not part of the design. Edge-swipe opening
  of the drawer is deliberately omitted so it cannot collide with the system back
  gesture.

### Left navigation drawer (`n1384`)

```text
layer                      absolute, top inset-top, bottom 0, z-index 40
├─ scrim                  full layer, --scrim
└─ drawer                 left 0, width 84% (max 344), r 0 16 16 0, shadow-drawer
    ├─ drawer-head        52px, padding 0 16: document title (12.5/600)
    └─ BrowsePanel        tabs: 缩略图 / 目录 / 书签 · spacer · "48 页"
        ├─ thumb-grid     padding 6 16 16, gap 12, 3 columns
        └─ thumb-cell     frame r6, current = 2px brand border + brand caption
```

- Opens from the pill's sidebar button. `app.browseTab` remembers the last drawer tab
  (it falls back to thumbnails if the current tab is not one of the three).
- Thumbnails scroll to the current page when the drawer opens and on returning to the
  thumbnail tab. Outline and bookmarks use the same list styles as the desktop rail.
- Closing: tap the remaining right strip / scrim, drag the drawer left (past 25% of its
  width, or a quick flick), press system back, or pick a page. Picking a page jumps
  there and closes the drawer.
- Attachments are not drawer tabs; they open from the more sheet as a single-tab
  bottom sheet.

### More sheet v2 (`n1609`)

```text
sheet                    390×520, r22, shadow-sheet
├─ grip-row              20px, grip 40×4
├─ head                  "更多" (15/600) + "{doc} · 第 12 / 48 页" (10.5 muted-2)
├─ group 阅读            label (11/600 muted-2) · row 夜间模式 + switch
├─ group 文档            rows: 添加书签/移除书签 + 第 N 页 · 附件 + "2 个 ›" ·
│                        分享 › · 导出 › · 文件信息 ›
└─ group 应用            row 设置 ›
```

- Rows are 48 px, padding 0 20 inside group containers, hairline separators between
  consecutive rows; icons 18 px muted; chevrons 16 px `--chevron`.
- The bookmark row is an action: its label switches between `添加书签` and `移除书签`
  and shows the current page on the right. The bookmark list lives in the drawer.
- `附件` opens the attachment sheet; `文件信息` opens the document info sheet;
  `设置` opens settings; `分享`/`导出` keep the Tauri-only toast.
- `夜间模式` and the settings theme control the same theme state.
- The more sheet no longer contains navigation entries, search, a progress bar or zoom
  controls.

### Search (`n971`)

```text
column
├─ search-head       56px, padding 0 12, gap 8: back(36) · input(38, r10, #F7F8FA, 1px border)
├─ result-meta       26px, padding 0 16: "12 处匹配 · 4 页" (10.5) · "按页排序" (10.5 brand)
├─ results           padding 4 12 12, gap 8
└─ hit card          padding 12, r10, 1px border; first hit brand-soft + brand-border
    ├─ hit-top       page chip 20h r5 brand-soft-2 (10) · "5 处" (9.5)
    └─ snippet       11.5/1.6
```

### Home (`n1022`)

```text
column
├─ home-head         56px, padding 0 16, gap 9: mark 26 r8 · "OFDBox Reader" 14/600 · settings 36
├─ home-body         padding 16 20 0
│   ├─ hero          padding 18 0 22, gap 10, centered:
│   │                mark 64 r18 brand + shadow · "打开一个文档开始" 18/700
│   │                · subtitle 10.5 · spacer 4 · open button 44 r11 brand (folder 16 + 13/600)
│   ├─ recent-head   30px: "最近打开" · "清空"
│   └─ recent row    58px, padding 0 10, gap 12, r10; first row #F7F8FA
│                    chip 34 r9 brand-soft (file 16) · name/path column · time 9.5
└─ home-area         24px
```

## Component mapping

| Design node | Implementation |
| --- | --- |
| `n1791` | `ui/src/screens/ReaderScreen.svelte` + `TopBar.svelte` + `PagePill.svelte` |
| `n1727` | `ui/src/screens/ReaderScreen.svelte` mobile branch |
| `n1384` | `ui/src/components/Drawer.svelte` + `ui/src/panels/BrowsePanel.svelte` |
| `n1609` | `ui/src/panels/MorePanel.svelte` |
| info row | `ui/src/panels/DocInfoPanel.svelte` |
| attachments row | `ui/src/panels/BrowsePanel.svelte` (single forced tab) |
| `n971` | `ui/src/panels/SearchPanel.svelte` |
| `n1022` | `ui/src/screens/HomeScreen.svelte` |
| settings entry | `ui/src/panels/SettingsPanel.svelte` |
| tokens | `ui/src/app.css` |

## Deliberate differences from the mock

1. **No fake status bar / home indicator**: the mock draws an iOS status bar (`9:41`,
   cellular, wifi, battery) and a home indicator because it is a static frame. A real
   app gets both from the OS; the UI only reserves `env(safe-area-inset-*)`.
2. **Zoom label is a real percentage** (fit-width on a 390 pt phone is ≈45%), not the
   design's "100%": the reader shows the same absolute zoom as the desktop app.
3. **Page toast only in immersive chrome**: the pill already shows the page when the
   toolbar is visible, so the transient badge is not drawn over it.
4. **Pinch-to-zoom is supported** (`touch-action: pan-x pan-y` with a two-pointer
   gesture). Double-tap zoom is not implemented or reserved.
5. **No left-edge drawer gesture**: opening the drawer is only through the pill's
   sidebar button, so the system back gesture is not contested.
6. **Memory settings are UI-only** until the engine port exposes `ReaderCacheOptions`.
7. **Share / export are Tauri-only** and currently report that in a toast.
8. **The shell follows user intent, not the input hardware**: the web build uses the
   browser's user agent, so a phone's "desktop site" mode opens the desktop shell while a
   mouse attached to a phone still leaves the mobile shell. Touch-first PCs open the desktop
   shell and support touch scrolling and two-finger pinch zooming. Native builds fix the
   shell at compile time.
9. **No device-preview frame or width breakpoint**: the app fills the window in both shells.
   A phone does not switch shells merely by rotating, and a desktop keeps the desktop shell in
   a narrow window. The web build has an interface-mode setting (`自动` / `电脑版` / `手机版`)
   for an explicit override; native builds expose no choice. Physical resolution and device
   pixel ratio do not choose the shell.

## Interaction rules

- Every interactive target is at least 36×36 pt; pill controls are 30×30 with a 46 px
  pill; rows in the more sheet are 48 px high.
- Mobile page tap toggles top bar + pill. A tap that ends a scroll or pinch does not
  toggle the chrome.
- Rotating the device never switches shells; the reader keeps its page and layouts adapt to
  the new viewport.
- The drawer closes on scrim tap, leftward drag (25% width or a 0.35 px/ms flick),
  system back, or page selection. Vertical scrolling inside the drawer never starts a
  drag, and the click synthesized after a drag is suppressed.
- Page turn: pill chevrons in single-page mode and normal continuous scrolling; the
  page index follows the page at the viewport centre.
- Opening a document resets the view explicitly: every mobile document opens in
  continuous fit-width mode. The desktop shell opens PPTX decks as one fitted slide per
  page and all other formats in continuous fit-width mode.
- Bookmarks are added/removed for the current page from the more sheet list action.
- The transient page badge reflects `(page) / count` after a page change while the
  chrome is hidden and fades out after 1.2 s.

# Mobile design spec (OpenPencil → implementation)

Extracted from the OpenPencil document `ofdbox-reader-desktop.op`, page
`OFDBox Reader · 移动端 UI` (`n789`), on 2026-11-22. The five frames are 390×844 pt:

| Frame | Node | Screen |
| --- | --- | --- |
| 移动端 · 阅读主界面 | `n791` | reader |
| 移动端 · 缩略图抽屉 | `n855` | reader + browse sheet |
| 移动端 · 搜索 | `n971` | search |
| 移动端 · 首页 · 最近文档 | `n1022` | home |
| 移动端 · 更多面板 | `n1089` | reader + more sheet |

## Tokens

| Token | Value | Used for |
| --- | --- | --- |
| `--brand` | `#3B5BDB` | open button, current page, progress fill, app mark |
| `--brand-soft` | `#EEF1FC` | active tab, file chips, first search hit |
| `--brand-soft-2` | `#DDE3FA` | search page chip |
| `--brand-border` | `#C6D0F5` | first search hit border |
| `--ink` | `#14171C` | primary text |
| `--ink-strong` | `#17191D` | small emphasized text |
| `--muted` | `#5A6372` | secondary text, sheet labels |
| `--muted-2` | `#8B94A3` | metadata, captions |
| `--bg` | `#FFFFFF` | surface |
| `--stage` | `#ECEEF2` | reader background |
| `--surface-2` | `#F7F8FA` | input, action badge, first recent row |
| `--hairline` | `#EDEFF3` | 1px separators |
| `--border` | `#E4E7ED` | input border, thumb border |
| `--border-2` | `#D5DAE3` | device frame border |
| `--track` / `--track-2` | `#E1E5EC` / `#E4E7ED` | progress track |
| `--scrim` | `#0B1220` @ 35% | sheet backdrop |

Radii: page 3, card 10, chip 9, icon button 10 (8 inside the pill), tab 8, primary
button 11, sheet 22, pill 999, app mark 8, hero mark 18, action badge 23.

Shadows: sheet `0 -8px 32px rgba(11,18,32,.25)`, page `0 8px 24px rgba(15,23,42,.12)`,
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
| tab | 12 / 600 (active) |
| thumbnail caption | 9.5 / 400 |
| search input | 12.5 / 400 |
| search meta | 10.5 / 400 |
| hit chip | 10 / 400 |
| hit snippet | 11.5 / 400, line-height 1.6 |
| more sheet title | 12 / 600 |
| more action label | 10.5 / 400 |

## Frame structure

### Reader (`n791`)

```text
column
├─ header            52px, padding 0 10, gap 4: back(36) · title(flex, 13/600, center) · search(36) · more(36)
├─ hairline          1px
├─ reader            fill; background #ECEEF2
│   ├─ page          358×506 at (16, 100), r3, shadow-page
│   ├─ page-pill     240×44 at (75, 645): ‹ 12/48 › | − 100% +
│   └─ progress      390×2 at y 702, fill 98px (25%)
└─ home-area         24px (OS home indicator area)
```

The implemented page box is derived from the engine geometry, not from the design's
358×506: at a 390 pt viewport the fit-width zoom gives a 358 pt wide A4 page, which is
the same rect.

### Browse sheet (`n855`)

```text
sheet                390×484, r22, shadow-sheet
├─ grip-row          22px, grip 40×4 r999 #D7DCE4
├─ tabs              44px, padding 0 16, gap 6: 缩略图 / 大纲 / 书签 · spacer · "48 页"
├─ thumb-grid        padding 6 16 16, gap 12, 3 columns
└─ thumb-cell        104 wide: frame 104×148 r6 border, caption 9.5 (current = brand)
```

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

### More sheet (`n1089`)

```text
sheet                390×310, r22
├─ grip-row          20px, grip 40×4
├─ sheet-title       30px, padding 0 20: "第 12 / 48 页" (12/600) · "25%" (11)
├─ progress          22px, padding 0 20: track 4px r999, fill brand
└─ action-grid       padding 16, gap 18, 4 columns × 2 rows
                     badge 46 r23 #F7F8FA (icon 21) · label 10.5
                     目录 缩略图 搜索 书签 / 夜间 分享 导出 设置
```

## Component mapping

| Design node | Implementation |
| --- | --- |
| `n791` | `ui/src/screens/ReaderScreen.svelte` |
| `n791/header` | `ui/src/components/TopBar.svelte` |
| `n791/page-pill` | `ui/src/components/PagePill.svelte` |
| `n855/sheet` | `ui/src/components/Sheet.svelte` + `ui/src/panels/BrowsePanel.svelte` |
| `n855/thumb-cell` | `ui/src/components/Thumb.svelte` |
| `n971` | `ui/src/panels/SearchPanel.svelte` |
| `n1022` | `ui/src/screens/HomeScreen.svelte` |
| `n1089/sheet` | `ui/src/panels/MorePanel.svelte` |
| settings entry | `ui/src/panels/SettingsPanel.svelte` |
| tokens | `ui/src/app.css` |

## Deliberate differences from the mock

1. **No fake status bar / home indicator**: the mock draws an iOS status bar (`9:41`,
   cellular, wifi, battery) and a home indicator because it is a static frame. A real
   app gets both from the OS; the UI only reserves `env(safe-area-inset-*)`.
2. **Zoom label is a real percentage** (fit-width on a 390 pt phone is ≈45%), not the
   design's "100%": the reader shows the same absolute zoom as the desktop app.
3. **Pinch-to-zoom is deferred** to the gesture phase; v1 has double-tap, the ± buttons
   and fit-width. Pinch needs a touch-action strategy that is verified on device first.
4. **Memory settings are UI-only** until the engine port exposes `ReaderCacheOptions`.
5. **Share / export are Tauri-only** and currently report that in a toast.

## Interaction rules

- Every interactive target is at least 36×36 pt; sheet actions are 46 pt badges.
- Sheets close on scrim tap; the search sheet is full-height and closes with its back
  arrow.
- Page turn: pill chevrons, or a horizontal swipe when the page has no horizontal
  scroll extent.
- Double tap toggles fit-width ↔ 2× fit-width.
- The progress strip under the page reflects `(page + 1) / count`.

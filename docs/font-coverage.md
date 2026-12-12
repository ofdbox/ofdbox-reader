# Font coverage

How the reader finds a glyph, what the bundled faces cover, and the known gap.

## The chain

1. An **embedded** font program in the document wins; its outlines are the document's own.
2. A **system** font for the requested family, on desktop (`SystemFonts`, `C:\Windows\Fonts` etc.).
3. A **bundled** face, aliased to the families a document is likely to name
   (`ui/public/fonts`, registered through `ensureCjkFonts`).
4. The **fallback** face, for a family nobody claims.

Web and Android have no step 2: those platforms rely on step 3 and 4 alone.

## What the bundled faces cover

| file | glyphs | scope |
| --- | --- | --- |
| `ofdbox-song-gb2312.ttf` | 7,543 | GB2312 |
| `ofdbox-hei-gb2312.ttf` | 7,543 | GB2312 |
| `ofdbox-kai-gb2312.ttf` | 7,545 | GB2312 |
| `ofdbox-mono.ttf` | 415 | Latin (Courier Prime) |

GB2312 is 6,763 hanzi, while a system CJK font such as SimSun carries 28,905 glyphs (GBK).
Characters outside GB2312 therefore have no glyph on web and Android, and draw `.notdef`
boxes. Measured on ten common name characters: `堃 喆 镕 昇 犇 贇 燚` are missing,
`淼 鑫 珺` are present.

## What is handled today

**Equivalent code points** (`ofdbox_folio_ir::equivalent_codepoints`). Unicode keeps several
code points for one mark and Chinese fonts disagree about which one they map: the bundled
GB2312 faces map the horizontal bar to `U+2015` and have no `U+2014`, so a page number written
as `— 2 —` drew boxes for both dashes while the digit was fine. All three frontends (OFD and
both PDF readers) retry through the table before falling back to `.notdef`. Only drawing is
affected; the text layer keeps the original code point, so copy and search are unchanged.

## Known gap

A hanzi outside GB2312 has no glyph in any bundled face, and no re-mapping can invent one.
Desktop is unaffected because a system font covers it.

## Planned: on-demand subsets (not started)

Ship no CJK face; instead, after a document opens, collect the characters it actually uses
(`documentFonts()` already returns the families the document names), request a font subset for
exactly those characters from the server, and register it like any other face. Costs:

- a server endpoint that subsets a source font per request (cacheable by the character set hash);
- a client cache so a second open of the same document costs nothing;
- a fallback for offline use, where the current bundled faces remain the answer.

This keeps the download small *and* covers any character, which neither shipping full fonts
(+16 MB per face) nor the equivalence table can do.

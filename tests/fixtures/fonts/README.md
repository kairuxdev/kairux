# Typography test fonts

Unmodified Noto Sans Arabic 2.013 and Noto Sans Devanagari 2.007,
provided by the system noto-fonts package. Both are licensed under
SIL OFL 1.1. License texts are included alongside the fonts.

Upstream sources:
- https://github.com/notofonts/arabic
- https://github.com/notofonts/devanagari

`NotoSansCJKkr-Subset.otf` is a subset of Noto Sans CJK KR 2.004
(SIL OFL 1.1, https://github.com/notofonts/noto-cjk) with 22 glyphs, made
with fontTools `pyftsubset` for the CFF tests. Its copyright notice is in
the font's name table; the license text is the one in OFL.txt.

`NotoColorEmoji-COLR-Subset.ttf` (44 glyphs, `COLR` version 1) and
`NotoColorEmoji-CBDT-Subset.ttf` (24 glyphs, `CBDT` bitmaps) are subsets
of Noto Color Emoji 2.034 and of the noto-fonts-emoji package (SIL OFL
1.1, https://github.com/googlefonts/noto-emoji), for the emoji tests.
`KairuxColor-Test.ttf` was built with fontTools for this project and has
one glyph per `COLR` paint format, extend mode and composite mode.
`color-glyphs.txt` holds pixels that Skia draws at 100 px for it and for
the first of those subsets. Each line has the font, the glyph, the column
and row from the origin (rows go down) and the premultiplied RGBA.

The variable Roboto subset of the TrueType tests is in
`lib/assets/fonts/Roboto`, because the Widget Gallery uses it too.

DejaVu Sans is also included for Arabic and Persian joining tests.
Its license is in DejaVu-LICENSE. Noto and DejaVu retain their
respective upstream licenses.

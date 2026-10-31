#!/usr/bin/env python3
"""把开源中文字体裁剪成 GB2312 子集，供 Web 端在 HTTP 环境下按需下载。

用法:
    python tools/subset_font.py --preset song \
        --input target/NotoSerifSC[wght].ttf \
        --output web/public/fonts/ofdbox-song-gb2312.ttf

    python tools/subset_font.py --preset hei \
        --input target/NotoSansSC[wght].ttf \
        --output web/public/fonts/ofdbox-hei-gb2312.ttf

    python tools/subset_font.py --preset kai \
        --input target/LXGWWenKai-Regular.ttf \
        --output web/public/fonts/ofdbox-kai-gb2312.ttf

依赖:
    python -m pip install fonttools

说明:
    - 字体族名改成 OFDBox 系列，避免与上游字体混淆（OFL 要求）；
    - 注入时使用的别名写在 PRESETS 里，和 web/src/remote_fonts.rs 保持一致。
"""

from __future__ import annotations

import argparse
import os
import sys

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

# 每种字体：族名、注入别名、上游来源（写进 name 表）。
PRESETS: dict[str, dict[str, object]] = {
    "song": {
        "family": "OFDBox Song",
        "source": "Noto Serif SC (OFL 1.1)",
        "aliases": [
            "宋体",
            "SimSun",
            "新宋体",
            "NSimSun",
            "宋体-简",
            "Songti SC",
            "Source Han Serif SC",
            "Noto Serif CJK SC",
            "Noto Serif SC",
        ],
    },
    "hei": {
        "family": "OFDBox Hei",
        "source": "Noto Sans SC (OFL 1.1)",
        "aliases": [
            "黑体",
            "SimHei",
            "微软雅黑",
            "Microsoft YaHei",
            "苹方",
            "PingFang SC",
            "Source Han Sans SC",
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "等线",
            "DengXian",
            "黑体-简",
        ],
    },
    "kai": {
        "family": "OFDBox Kai",
        "source": "LXGW WenKai (OFL 1.1)",
        "aliases": [
            "楷体",
            "KaiTi",
            "楷体_GB2312",
            "Kaiti SC",
            "LXGW WenKai",
            "霞鹜文楷",
            "Klee One",
        ],
    },
}


def gb2312_chars() -> str:
    """GB2312 全部可解码字符（6763 汉字 + 682 符号）。"""
    chars: set[str] = set()
    for high in range(0xA1, 0xF8):
        for low in range(0xA1, 0xFF):
            try:
                chars.add(bytes([high, low]).decode("gb2312"))
            except UnicodeDecodeError:
                continue
    # ASCII 可打印字符 + 常见控制（空格）
    chars.update(chr(code) for code in range(0x20, 0x7F))
    chars.add("\u3000")  # 全角空格
    chars.add("\u00a0")  # 不换行空格
    return "".join(sorted(chars))


def instance_regular(font: TTFont) -> TTFont:
    """可变字体固定到 wght=400；已经是静态字体就原样返回。"""
    if "fvar" not in font:
        return font
    return instancer.instantiateVariableFont(font, {"wght": 400}, inplace=False)


def rename(font: TTFont, family: str, source: str, version: str) -> None:
    """改字体族名/全名/PostScript 名，并写入子集说明。"""
    name = font["name"]
    postscript = family.replace(" ", "")
    for name_id, value in [
        (1, family),  # family
        (3, f"{family};{version}"),  # unique id
        (4, family),  # full name
        (6, postscript),  # postscript name
        (16, family),  # typographic family
    ]:
        name.setName(value, name_id, 3, 1, 0x409)  # Windows / Unicode BMP / en-US
        name.setName(value, name_id, 1, 0, 0)  # Mac / Roman / en

    # 中文名也写成同样的族名，方便识别。
    for name_id, value in [(1, family), (4, family)]:
        name.setName(value, name_id, 3, 1, 0x804)  # 简体中文

    name.setName(f"{family} GB2312 subset (built from {source})", 10, 3, 1, 0x409)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--preset", required=True, choices=sorted(PRESETS))
    parser.add_argument("--input", required=True, help="上游 TTF（可变或静态）")
    parser.add_argument("--output", required=True, help="输出子集 TTF")
    parser.add_argument("--version", default="1", help="子集版本号，写进字体名和 URL")
    args = parser.parse_args()

    preset = PRESETS[args.preset]
    family = str(preset["family"])
    source = str(preset["source"])

    font = TTFont(args.input)
    print(f"输入: {args.input}（{os.path.getsize(args.input) / 1048576:.2f} MB）")
    font = instance_regular(font)
    print(f"固定字重后字形数: {len(font.getGlyphOrder())}")

    chars = gb2312_chars()
    print(f"GB2312 字符数: {len(chars)}")

    options = subset.Options()
    options.hinting = False
    options.desubroutinize = True
    options.layout_features = []  # 阅读器只做字形映射，不需要 GSUB/GPOS
    options.drop_tables += ["DSIG", "STAT", "MVAR", "HVAR", "VVAR", "gasp"]
    options.name_IDs = ["*"]
    options.name_languages = ["*"]
    options.notdef_outline = True
    options.recalc_bounds = True
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(text=chars)
    subsetter.subset(font)

    rename(font, family, source, args.version)

    font.save(args.output)
    size = os.path.getsize(args.output)
    print(f"输出: {args.output}（{size / 1048576:.2f} MB）")
    print(f"字形数: {len(font.getGlyphOrder())}")
    print(f"别名: {' / '.join(str(alias) for alias in preset['aliases'])}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

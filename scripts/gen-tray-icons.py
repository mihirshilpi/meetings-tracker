#!/usr/bin/env python3
"""Renders the menu-bar glyphs of UI-SPEC 2.8 into apps/desktop/src-tauri/icons/tray/.

A "transcript" mark (three lines and a dot) at 16 pt (32 px @2x, 16 px @1x). Idle is a black template image (macOS
recolours it for the menu bar). The other states are non-template so their 5 pt status dot keeps its colour; their
lines are a neutral grey that reads on both light and dark menu bars (MAC-CHECKLIST M-10 verifies legibility).

    python3 scripts/gen-tray-icons.py
"""
from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "apps/desktop/src-tauri/icons/tray"
STATES = {
    "idle": None,
    "detected": (0, 122, 255, 255),      # --accent default (#007AFF)
    "recording": (255, 59, 48, 255),     # systemRed
    "processing": (142, 142, 147, 255),  # --label-secondary
    "problem": (255, 149, 0, 255),       # systemOrange
}


def glyph(scale: int, dot) -> Image.Image:
    size = 16 * scale
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    line = (0, 0, 0, 255) if dot is None else (128, 128, 128, 255)
    w = max(1, round(1.5 * scale))
    # three left-aligned transcript lines of decreasing length
    for y, length in ((4, 11), (8, 9), (12, 6)):
        d.rounded_rectangle(
            [2 * scale, y * scale - w // 2, (2 + length) * scale, y * scale - w // 2 + w],
            radius=w // 2,
            fill=line,
        )
    # the dot: plain mark for idle, coloured 5 pt status dot bottom-right otherwise
    r = 2.5 * scale
    cx, cy = 12.5 * scale, 12 * scale
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=line if dot is None else dot)
    return img


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for name, dot in STATES.items():
        glyph(2, dot).save(OUT / f"{name}@2x.png")
        glyph(1, dot).save(OUT / f"{name}.png")
        print(OUT / f"{name}@2x.png")


if __name__ == "__main__":
    main()

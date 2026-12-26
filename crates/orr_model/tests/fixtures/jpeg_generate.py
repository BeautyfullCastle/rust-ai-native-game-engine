#!/usr/bin/env python3
"""Writes the tiny JPEG fixtures with Pillow (made with 12.1.1). Run from any directory."""
from pathlib import Path
from PIL import Image

OUT = Path(__file__).resolve().parent / "jpeg"
# Quadrants: top left, top right, bottom left, bottom right.
COLORS = [(220, 30, 30), (30, 200, 40), (40, 60, 210), (240, 220, 50)]
GRAYS = [20, 90, 170, 250]


def quadrants(mode, values, width=24, height=16):
    image = Image.new(mode, (width, height))
    for i, value in enumerate(values):
        x, y = (i % 2) * width // 2, (i // 2) * height // 2
        image.paste(value, (x, y, x + width // 2, y + height // 2))
    return image


OUT.mkdir(exist_ok=True)
color = quadrants("RGB", COLORS)
gray = quadrants("L", GRAYS)
color.save(OUT / "baseline.jpg", quality=95, subsampling=0)
color.save(OUT / "subsampled.jpg", quality=95, subsampling=2)
color.save(OUT / "progressive.jpg", quality=95, subsampling=2, progressive=True)
color.save(OUT / "restarts.jpg", quality=95, subsampling=2, restart_marker_blocks=1)
gray.save(OUT / "gray.jpg", quality=95)
gray.save(OUT / "gray_progressive.jpg", quality=95, progressive=True)
color.convert("CMYK").save(OUT / "cmyk.jpg", quality=95)
color.save(OUT / "rgb_stored.jpg", quality=95, keep_rgb=True)

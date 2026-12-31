"""Writes new_game/player.png and new_game/coin.png: the pictures of the 2D game that `orr new` makes.

The player is a blue square with two eyes. The coin is a sheet of eight cells side by side: half a turn, after which
a coin looks the same again.

The pictures are drawn only from these numbers, so they have no author besides this repository and no license to
keep: they are released under CC0 1.0 (public domain).

Run: python crates/orr_cli/templates/make_pictures.py
"""
import math
import struct
import zlib
from pathlib import Path

SIDE = 128
CELLS = 8
FINE = 4  # samples per pixel on each axis, for soft edges
CLEAR = (0.0, 0.0, 0.0, 0.0)


def inside_round_box(x, y, half, radius):
    dx, dy = max(abs(x) - half + radius, 0.0), max(abs(y) - half + radius, 0.0)
    return math.hypot(dx, dy) <= radius


def player(x, y):
    """The color at x, y: -1 to 1, y up."""
    if not inside_round_box(x, y, 0.98, 0.3):
        return CLEAR
    for eye in (-0.38, 0.38):
        if math.hypot(x - eye, (y - 0.2) * 0.8) < 0.09:
            return (20, 28, 48, 255)
        if math.hypot(x - eye, (y - 0.2) * 0.8) < 0.22:
            return (255, 255, 255, 255)
    if y < -0.3 and abs(math.hypot(x, y + 0.15) - 0.38) < 0.055 and abs(x) < 0.36:
        return (20, 28, 48, 255)
    if not inside_round_box(x, y, 0.86, 0.2):
        return (92, 160, 208, 255)
    return (160, 218, 249, 255)


def coin(x, y, turn):
    width = max(abs(math.cos(turn)), 0.12) * 0.96
    r = math.hypot(x / width, y / 0.96)
    if r > 1.0:
        return CLEAR
    if r > 0.82:
        return (214, 150, 30, 255)
    if abs(x / width) < 0.13 and abs(y) < 0.45:
        return (214, 150, 30, 255)
    return (255, 238, 137, 255)


def pixel(color_at, px, py):
    total = [0.0] * 4
    for i in range(FINE * FINE):
        x = (px + (i % FINE + 0.5) / FINE) / SIDE * 2 - 1
        y = 1 - (py + (i // FINE + 0.5) / FINE) / SIDE * 2
        r, g, b, a = color_at(x, y)
        for k, value in enumerate((r * a, g * a, b * a, a)):
            total[k] += value
    alpha = total[3]
    return bytes([round(c / alpha) if alpha else 0 for c in total[:3]] + [round(alpha / FINE**2)])


def write(name, cells):
    rows = [b"\0" + b"".join(pixel(cell, x, y) for cell in cells for x in range(SIDE)) for y in range(SIDE)]

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", SIDE * len(cells), SIDE, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b"")
    path = Path(__file__).parent / "new_game" / name
    path.write_bytes(png)
    print(path, len(png), "bytes")


write("player.png", [player])
write("coin.png", [lambda x, y, i=i: coin(x, y, math.pi * i / CELLS) for i in range(CELLS)])

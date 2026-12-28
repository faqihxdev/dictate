# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=2", "pillow>=11"]
# ///
"""Draws the Dictate logo, five white bars each with a ridge down it, into every icon file.

Run from anywhere: uv run scripts/make_icons.py
"""

from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).parent.parent
ICONS = ROOT / "src-tauri" / "icons"

# Canvas size: bar width, gap, and the heights of the outer, inner and middle bars. Each size
# is laid out on whole pixels, because a scaled-down mark has blurred bars.
MARK = {
    16: (2, 1, 6, 10, 14),
    20: (2, 2, 6, 12, 18),
    24: (3, 2, 8, 14, 22),
    28: (3, 3, 10, 18, 26),
    32: (4, 2, 12, 20, 30),
    36: (4, 3, 12, 24, 34),
    40: (5, 3, 14, 26, 38),
    48: (6, 4, 18, 32, 46),
    64: (8, 5, 22, 40, 60),
    256: (30, 18, 88, 160, 238),
}
# macOS puts a mark without a tile on a light grey one, where white is hard to see.
TILED = {
    32: (2, 2, 6, 12, 18),
    64: (4, 4, 14, 26, 38),
    128: (10, 6, 28, 52, 76),
    256: (20, 12, 56, 102, 152),
    512: (40, 24, 114, 206, 306),
    1024: (80, 48, 226, 412, 612),
}
HEADER = [16, 20, 24, 28, 32, 48]

LIGHT = np.array([-0.52, -0.62]) / np.hypot(0.52, 0.62)
SHADE = 192


def smooth(v):
    v = np.clip(v, 0, 1)
    return v * v * (3 - 2 * v)


def draw(n, layout, tile=False):
    width, gap, outer, inner, middle = layout
    s = max(3, 384 // n)  # samples per pixel, each way
    across = (np.arange(n * s, dtype=np.float32) + 0.5) / s
    x, y = np.meshgrid(across, across)
    tone, alpha, outside = np.zeros_like(x), np.zeros_like(x), np.full_like(x, n)

    left = (n - 5 * width - 4 * gap + 1) // 2
    r = width / 2
    for i, height in enumerate((outer, inner, middle, inner, outer)):
        top = (n - height) / 2
        dx = x - (left + i * (width + gap) + r)
        dy = y - np.clip(y, top + r, top + height - r)
        d = np.maximum(np.hypot(dx, dy), 1e-6)
        away = -(dx * LIGHT[0] + dy * LIGHT[1]) / d  # -1 faces the light, 1 faces away
        lit = 255 - (255 - SHADE) * smooth((away + 0.62) / 1.3) - 9 * (y - top) / height
        tone = np.where(d <= r, lit, tone)
        alpha = np.where(d <= r, 1, alpha)
        outside = np.minimum(outside, np.maximum(d - r, 0))

    # A dark edge and a soft shadow, lost on a dark taskbar, show the white on a light one.
    hair = (0.5 if n <= 64 else 0.3) * np.clip(1 - (outside - max(1, n / 150)) * s, 0, 1)
    soft = 0.16 * np.exp(-((outside / (n * 0.02)) ** 2))
    cover = alpha + np.maximum(hair, soft) * (1 - alpha)
    light = tone * alpha
    if tile:
        # Apple's grid: 824 of 1024, with corners that curve in gradually.
        half = round(n * 412 / 1024)
        inside = np.abs((x - n / 2) / half) ** 5 + np.abs((y - n / 2) / half) ** 5 <= 1
        ground = 30 - 18 * y / n
        light = np.where(inside, light + ground * (1 - cover), 0)
        cover = inside.astype(np.float32)

    # Averaged with the colour weighted by coverage, so edges don't pick up a dark fringe.
    a, t = (v.reshape(n, s, n, s).mean(axis=(1, 3)) for v in (cover, light))
    out = np.empty((n, n, 4), np.uint8)
    out[..., :3] = np.round(np.clip(t / np.maximum(a, 1e-6), 0, 255))[..., None]
    out[..., 3] = np.round(a * 255)
    return Image.fromarray(out, "RGBA")


def save(frames, path, **options):
    frames[-1].save(path, append_images=frames[:-1], **options)
    print(path.relative_to(ROOT))


marks = {n: draw(n, layout) for n, layout in MARK.items()}
save(list(marks.values()), ICONS / "icon.ico", sizes=[(n, n) for n in marks])
save([draw(n, layout, tile=True) for n, layout in TILED.items()], ICONS / "icon.icns")
save([marks[32]], ICONS / "icon.png")
for n in HEADER:
    save([marks[n]], ROOT / "ui" / "logo" / f"{n}.png")

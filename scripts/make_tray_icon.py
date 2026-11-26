# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=10"]
# ///
"""Draw the macOS menu bar icon: black waveform bars on transparent, used as a template image."""

import sys

from PIL import Image, ImageDraw

SCALE = 8
SIZE = 54  # macOS shows menu bar icons 18 pt tall, so this is sharp at 3x.
big = SIZE * SCALE
img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
d = ImageDraw.Draw(img)

heights = [0.34, 0.62, 0.92, 0.62, 0.34]
bar_w, gap = 6 * SCALE, 4 * SCALE
total = len(heights) * bar_w + (len(heights) - 1) * gap
x = (big - total) // 2
for h in heights:
    bar_h = int(big * h)
    top = (big - bar_h) // 2
    d.rounded_rectangle((x, top, x + bar_w, top + bar_h), radius=bar_w // 2, fill=(0, 0, 0, 255))
    x += bar_w + gap

img.resize((SIZE, SIZE), Image.LANCZOS).save(sys.argv[1])

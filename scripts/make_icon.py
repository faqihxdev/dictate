# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=10"]
# ///
"""Draw the Dictate app icon (white waveform bars on black) as a 1024 px PNG."""

import sys

from PIL import Image, ImageDraw

SIZE = 1024
img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
d = ImageDraw.Draw(img)
d.rounded_rectangle((0, 0, SIZE - 1, SIZE - 1), radius=230, fill=(0, 0, 0, 255))

heights = [0.28, 0.52, 0.78, 0.52, 0.28]
bar_w, gap = 96, 64
total = len(heights) * bar_w + (len(heights) - 1) * gap
x = (SIZE - total) // 2
for h in heights:
    bar_h = int(SIZE * h)
    top = (SIZE - bar_h) // 2
    d.rounded_rectangle((x, top, x + bar_w, top + bar_h), radius=bar_w // 2, fill=(255, 255, 255, 255))
    x += bar_w + gap

img.save(sys.argv[1])

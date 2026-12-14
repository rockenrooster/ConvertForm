"""Draws ConvertForm's icon: four rounded blocks in a pinwheel around a square opening, tilted as if turning (the shape
of Resizer3's and ResizerRust's icons, in ConvertForm's colours). Each size is drawn on its own, eight times larger,
then scaled down. Writes crates/cf-app/assets/ConvertForm.ico (16-256 px), icon.png (256) and icon_48.rgba (the
window icon). Run: python tools/app_icon.py"""
import math
import pathlib
import sys

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "cf-app" / "assets"
SS = 8  # drawn this many times larger, then scaled down
ANGLE = -12  # degrees, clockwise
# Resizer3's places: blue top, red right, yellow bottom, green left.
TOP, RIGHT, BOTTOM, LEFT = (92, 124, 255), (255, 92, 138), (255, 181, 71), (45, 212, 191)


def shade(c, k):
    """k > 0 lightens towards white, k < 0 darkens."""
    return tuple(int(round(v + (255 - v) * k)) if k > 0 else int(round(v * (1 + k))) for v in c)


def diagonal(size, a, b):
    y = np.linspace(0, 1, size)[:, None]
    x = np.linspace(0, 1, size)[None, :]
    t = ((x + y) / 2)[..., None]
    return Image.fromarray((np.array(a, float) * (1 - t) + np.array(b, float) * t).astype(np.uint8), "RGB").convert("RGBA")


def icon(n):
    u = n * SS
    a = math.radians(abs(ANGLE))
    side = u * 0.95 / (math.cos(a) + math.sin(a))  # the tilted square still fits
    t, g = side * 0.29, side * 0.04  # block thickness, gap
    x0 = y0 = (u - side) / 2
    boxes = [
        (x0, y0, x0 + side - t - g, y0 + t),  # top, from the top-left corner
        (x0 + side - t, y0, x0 + side, y0 + side - t - g),  # right, from the top-right corner
        (x0 + t + g, y0 + side - t, x0 + side, y0 + side),  # bottom, from the bottom-right corner
        (x0, y0 + t + g, x0 + t, y0 + side),  # left, from the bottom-left corner
    ]
    layer = Image.new("RGBA", (u, u), (0, 0, 0, 0))
    shape = Image.new("L", (u, u), 0)
    for box, color in zip(boxes, (TOP, RIGHT, BOTTOM, LEFT)):
        m = Image.new("L", (u, u), 0)
        ImageDraw.Draw(m).rounded_rectangle(box, radius=round(max(0.6 * SS, side * 0.08)), fill=255)
        layer.paste(diagonal(u, shade(color, 0.22), shade(color, -0.1)), mask=m)
        shape = ImageChops.lighter(shape, m)
    layer.putalpha(shape)
    if n >= 40:  # a soft shadow for light backgrounds; smaller, it only blurs
        shadow = Image.new("RGBA", (u, u), (0, 0, 0, 0))
        shadow.putalpha(shape.point(lambda v: int(v * 0.32)))
        shadow = ImageChops.offset(shadow.filter(ImageFilter.GaussianBlur(u * 0.018)), 0, round(u * 0.012))
        layer = Image.alpha_composite(shadow, layer)
    return layer.rotate(ANGLE, resample=Image.BICUBIC, center=(u / 2, u / 2)).resize((n, n), Image.BOX)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [icon(n) for n in sizes]
    frames[-1].save(OUT / "icon.png")
    frames[-1].save(OUT / "ConvertForm.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    (OUT / "icon_48.rgba").write_bytes(frames[sizes.index(48)].tobytes())
    print("wrote", OUT)


if __name__ == "__main__":
    sys.exit(main())

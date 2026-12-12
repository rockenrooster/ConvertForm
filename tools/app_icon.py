"""Draws ConvertForm's icon: a rounded tile in the three tabs' colours (teal images, blue audio, violet video) with a
white two-arrow cycle (convert). Writes crates/cf-app/assets/ConvertForm.ico (16-256 px), icon.png (256) and
icon_48.rgba (the window icon). Run: python tools/app_icon.py"""
import math
import pathlib
import sys

from PIL import Image, ImageDraw, ImageFilter

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "cf-app" / "assets"
S = 1024


def lerp(a, b, t):
    return tuple(int(round(a[i] + (b[i] - a[i]) * t)) for i in range(len(a)))


def gradient(size):
    teal, blue, violet = (45, 212, 191), (92, 124, 255), (168, 108, 255)
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        for x in range(size):
            t = (x * 0.55 + y * 0.45) / size
            px[x, y] = lerp(teal, blue, t / 0.5) if t < 0.5 else lerp(blue, violet, (t - 0.5) / 0.5)
    return img


def tile(size):
    mask = Image.new("L", (size, size), 0)
    margin = int(size * 0.06)
    ImageDraw.Draw(mask).rounded_rectangle([margin, margin, size - margin, size - margin], radius=int(size * 0.22), fill=255)
    base = gradient(size).convert("RGBA")
    # A soft light from the top left.
    glow = Image.new("L", (size, size), 0)
    ImageDraw.Draw(glow).ellipse([-size * 0.3, -size * 0.45, size * 0.75, size * 0.55], fill=70)
    glow = glow.filter(ImageFilter.GaussianBlur(size * 0.08))
    white = Image.new("RGBA", (size, size), (255, 255, 255, 255))
    base = Image.composite(white, base, glow)
    base.putalpha(mask)
    return base


def arrows(size):
    layer = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    c = size / 2
    r = size * 0.235
    w = size * 0.095
    white = (255, 255, 255, 255)
    for start in (200, 20):  # two arcs going clockwise, each ending in a head
        end = start + 118
        d.arc([c - r, c - r, c + r, c + r], start=start, end=end, fill=white, width=int(w))
        a = math.radians(end)
        ex, ey = c + (r - w / 2) * math.cos(a), c + (r - w / 2) * math.sin(a)  # the middle of the stroke's end
        tx, ty = -math.sin(a), math.cos(a)  # clockwise tangent (y points down)
        rx, ry = math.cos(a), math.sin(a)  # outward
        half = w * 1.15
        tip = (ex + tx * w * 1.35, ey + ty * w * 1.35)
        d.polygon([(ex + rx * half, ey + ry * half), (ex - rx * half, ey - ry * half), tip], fill=white)
    return layer, None


def main():
    big = tile(S)
    glyph, _ = arrows(S)
    big.alpha_composite(glyph)
    OUT.mkdir(parents=True, exist_ok=True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [big.resize((n, n), Image.LANCZOS) for n in sizes]
    frames[-1].save(OUT / "icon.png")
    frames[-1].save(OUT / "ConvertForm.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    icon48 = big.resize((48, 48), Image.LANCZOS)
    (OUT / "icon_48.rgba").write_bytes(icon48.tobytes())
    print("wrote", OUT)


if __name__ == "__main__":
    sys.exit(main())

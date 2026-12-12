"""Output quality of two converters on the same inputs, measured against a reference made from the source.

  python tools/bench/quality.py --source DIR --out NAME=DIR --out NAME=DIR [--sample 12] [--json FILE]

For each sampled source picture, each converter's output (found by file name) is compared with the source brought to
the output's size: resized in linear light with Lanczos3 from the full-resolution source (the physically right
smaller picture), and also resized in gamma space (how most resizers work). Scores:
  - SSIM of the luma against the linear-light reference (1.0 is identical; higher is better)
  - PSNR of RGB against both references, in dB (higher is better)
  - "blur PSNR": PSNR after a 3x3 blur of both, closer to how dithered pictures (GIF) are seen
  - sharpness: mean gradient of the luma, as a share of the reference's (100% = as sharp as the reference)
Sources the Python imaging library cannot read (HEIC) are skipped; the tools' outputs (JPEG, WebP, PNG, TIFF, BMP,
GIF, ICO) all can be read."""
import argparse
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageOps
from scipy.ndimage import gaussian_filter, uniform_filter

Image.MAX_IMAGE_PIXELS = None
PICTURES = {".jpg", ".jpeg", ".png", ".tif", ".tiff", ".webp", ".bmp", ".gif"}


def to_linear(srgb):
    v = srgb / 255.0
    return np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)


def to_srgb(linear):
    v = np.clip(linear, 0.0, 1.0)
    return np.where(v <= 0.0031308, v * 12.92, 1.055 * np.power(v, 1 / 2.4) - 0.055) * 255.0


def resize_float(rgb, size, linear):
    """Lanczos3 resize of a float RGB array (0-255) to size (w, h), per channel in 32-bit float."""
    data = to_linear(rgb) if linear else rgb
    channels = [np.asarray(Image.fromarray(data[:, :, c].astype(np.float32), mode="F").resize(size, Image.LANCZOS)) for c in range(3)]
    out = np.stack(channels, axis=2).astype(np.float64)
    return to_srgb(out) if linear else np.clip(out, 0, 255)


def load(path):
    image = Image.open(path)
    if path.suffix.lower() == ".ico":
        image.size = max(image.ico.sizes())
    image = ImageOps.exif_transpose(image) if path.suffix.lower() in (".jpg", ".jpeg", ".tif", ".tiff", ".webp", ".png") else image
    if image.mode in ("RGBA", "LA", "PA") or (image.mode == "P" and "transparency" in image.info):
        background = Image.new("RGB", image.size, (255, 255, 255))
        rgba = image.convert("RGBA")
        background.paste(rgba, mask=rgba.split()[3])
        image = background
    return np.asarray(image.convert("RGB"), dtype=np.float64)


def luma(rgb):
    return rgb[:, :, 0] * 0.299 + rgb[:, :, 1] * 0.587 + rgb[:, :, 2] * 0.114


def ssim(a, b):
    c1, c2 = (0.01 * 255) ** 2, (0.03 * 255) ** 2
    mu_a, mu_b = gaussian_filter(a, 1.5), gaussian_filter(b, 1.5)
    var_a = gaussian_filter(a * a, 1.5) - mu_a * mu_a
    var_b = gaussian_filter(b * b, 1.5) - mu_b * mu_b
    cov = gaussian_filter(a * b, 1.5) - mu_a * mu_b
    s = ((2 * mu_a * mu_b + c1) * (2 * cov + c2)) / ((mu_a * mu_a + mu_b * mu_b + c1) * (var_a + var_b + c2))
    return float(s.mean())


def psnr(a, b):
    mse = float(np.mean((a - b) ** 2))
    return 99.0 if mse == 0 else 10 * np.log10(255.0 * 255.0 / mse)


def sharpness(y):
    gy, gx = np.gradient(y)
    return float(np.mean(np.hypot(gx, gy)))


def find_output(folder, stem):
    for path in sorted(Path(folder).rglob("*")):
        if path.is_file() and path.stem.lower() == stem.lower() and path.suffix.lower() in PICTURES | {".ico"}:
            return path
    return None


def evaluate(source_dir, outputs, sample=12):
    sources = sorted(p for p in Path(source_dir).rglob("*") if p.suffix.lower() in PICTURES)
    if not sources:
        return {}
    step = max(1, len(sources) // sample)
    chosen = sources[::step][:sample]
    scores = {name: [] for name in outputs}
    for source in chosen:
        found = {name: find_output(folder, source.stem) for name, folder in outputs.items()}
        if not any(found.values()):
            continue
        original = load(source)
        references = {}
        for name, path in found.items():
            if path is None:
                continue
            out = load(path)
            h, w = out.shape[:2]
            if (w, h) not in references:
                if (w, h) == (original.shape[1], original.shape[0]):
                    references[(w, h)] = (original, original)
                else:
                    references[(w, h)] = (resize_float(original, (w, h), True), resize_float(original, (w, h), False))
            linear_ref, gamma_ref = references[(w, h)]
            y_ref, y_out = luma(linear_ref), luma(out)
            scores[name].append({
                "ssim": ssim(y_out, y_ref),
                "psnr_linear": psnr(out, linear_ref),
                "psnr_gamma": psnr(out, gamma_ref),
                "blur_psnr": psnr(uniform_filter(out, size=(3, 3, 1)), uniform_filter(linear_ref, size=(3, 3, 1))),
                "sharpness": sharpness(y_out) / max(sharpness(y_ref), 1e-9),
                "size": (w, h),
            })
    summary = {}
    for name, rows in scores.items():
        if not rows:
            summary[name] = None
            continue
        summary[name] = {key: round(float(np.mean([r[key] for r in rows])), 4) for key in ("ssim", "psnr_linear", "psnr_gamma", "blur_psnr", "sharpness")}
        summary[name]["files"] = len(rows)
        summary[name]["output_size"] = "x".join(map(str, rows[0]["size"]))
    return summary


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", required=True)
    parser.add_argument("--out", action="append", required=True, help="NAME=DIR")
    parser.add_argument("--sample", type=int, default=12)
    parser.add_argument("--json")
    args = parser.parse_args()
    outputs = dict(item.split("=", 1) for item in args.out)
    summary = evaluate(args.source, outputs, args.sample)
    for name, s in summary.items():
        if s is None:
            print(f"{name:14} no outputs")
        else:
            print(f"{name:14} SSIM {s['ssim']:.4f}  PSNR {s['psnr_linear']:.2f} dB (gamma ref {s['psnr_gamma']:.2f})  "
                  f"blur PSNR {s['blur_psnr']:.2f}  sharpness {s['sharpness'] * 100:.0f}%  [{s['files']} files, {s['output_size']}]")
    if args.json:
        Path(args.json).write_text(json.dumps(summary, indent=2))


if __name__ == "__main__":
    sys.exit(main())

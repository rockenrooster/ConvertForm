"""Output quality of two video converters on the same inputs.

  python tools/bench/video_quality.py --source DIR --out NAME=DIR --out NAME=DIR [--exe ConvertForm.exe]

Each output's video is compared frame by frame with its source by FFmpeg's ssim and psnr filters (both brought to
8-bit 4:2:0 at the output's size first, so 10-bit outputs compare fairly), run by the ffmpeg built into ConvertForm:
  - SSIM (All), 1.0 is identical; PSNR (average), dB; both higher is better
  - the output's video bitrate in kb/s (same quality at a lower bitrate is better)"""
import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

VIDEO = {".mp4", ".mkv", ".webm", ".mov", ".m4v", ".avi"}


def measure(exe, output, source):
    env = dict(os.environ, CONVERTFORM_FFMPEG="1")
    # Frames paired by their index, not their timestamps: MKV keeps milliseconds, so a 30 fps output's times drift
    # against its source's and frames would be paired with their neighbours.
    graph = ("[0:v]format=yuv420p,settb=1/30,setpts=N,split=2[o1][o2];"
             "[1:v]format=yuv420p,settb=1/30,setpts=N[s];[s][o1]scale2ref=flags=bicubic[s1][o1b];[s1]split=2[sa][sb];"
             "[o1b][sa]ssim[x];[o2][sb]psnr[y]")
    run = subprocess.run([exe, "-hide_banner", "-nostats", "-i", str(output), "-i", str(source), "-filter_complex", graph,
                          "-map", "[x]", "-f", "null", "-", "-map", "[y]", "-f", "null", "-"],
                         capture_output=True, text=True, errors="replace", env=env)
    log = run.stderr
    ssim = re.search(r"SSIM .*All:([0-9.]+)", log)
    psnr = re.search(r"PSNR .*average:([0-9.inf]+)", log)
    probe = subprocess.run([exe, "-hide_banner", "-i", str(output)], capture_output=True, text=True, errors="replace", env=env).stderr
    bitrate = re.search(r"Video:.*?(\d+) kb/s", probe) or re.search(r"bitrate: (\d+) kb/s", probe)
    return {
        "ssim": float(ssim.group(1)) if ssim else None,
        "psnr": float(psnr.group(1)) if psnr and psnr.group(1) != "inf" else None,
        "kbps": int(bitrate.group(1)) if bitrate else None,
        "mb": round(output.stat().st_size / 1048576, 2),
    }


def evaluate(exe, source_dir, outputs):
    sources = sorted(p for p in Path(source_dir).iterdir() if p.suffix.lower() in VIDEO)
    summary = {}
    for name, folder in outputs.items():
        rows = []
        for source in sources:
            found = [p for p in Path(folder).rglob("*") if p.is_file() and p.stem.lower() == source.stem.lower() and p.suffix.lower() in VIDEO]
            if found:
                rows.append(measure(exe, found[0], source))
        good = [r for r in rows if r["ssim"] is not None]
        summary[name] = {
            "files": len(rows),
            "ssim": round(sum(r["ssim"] for r in good) / len(good), 5) if good else None,
            "psnr": round(sum(r["psnr"] for r in good if r["psnr"]) / max(1, sum(1 for r in good if r["psnr"])), 2) if good else None,
            "mb": round(sum(r["mb"] for r in rows), 2),
        } if rows else None
    return summary


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", required=True)
    parser.add_argument("--out", action="append", required=True, help="NAME=DIR")
    parser.add_argument("--exe", default=str(Path(__file__).resolve().parents[2] / "target" / "release" / "ConvertForm.exe"))
    args = parser.parse_args()
    print(json.dumps(evaluate(args.exe, args.source, dict(item.split("=", 1) for item in args.out)), indent=2))


if __name__ == "__main__":
    sys.exit(main())

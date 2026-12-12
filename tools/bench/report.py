"""Turns bench.py's JSON results into the Markdown tables of docs/BENCHMARKS.md.

  python tools/bench/report.py results-images.json results-audio.json results-video.json > tables.md

Times are the medians of the runs; "Faster" is the original's time divided by ConvertForm's. Quality columns come
from --quality runs: SSIM and PSNR against the source for pictures and video; for audio, whether lossless outputs
are sample-exact, else the SNR of lossy ones."""
import json
import sys


def quality_cells(group, q):
    if not q:
        return "", ""
    o, c = q.get("original"), q.get("convertform")
    if group == "Images":
        cell = lambda s: f"SSIM {s['ssim']:.4f}, {s['psnr_linear']:.2f} dB" if s else "no files"
    elif group == "Video":
        cell = lambda s: f"SSIM {s['ssim']:.4f}, {s['psnr']:.2f} dB" if s and s.get("ssim") else "no files"
    else:
        def cell(s):
            if not s:
                return "no files"
            if s["exact"] == s["files"]:
                return "sample-exact"
            return f"SNR {s['snr_db']:.1f} dB" if s.get("snr_db") is not None else "-"
    return cell(o), cell(c)


def main():
    rows = []
    for path in sys.argv[1:]:
        rows += json.load(open(path, encoding="utf-8"))
    groups = {}
    for row in rows:
        groups.setdefault((row["group"], row["original"]), []).append(row)
    for (group, original), items in groups.items():
        print(f"### {group}: {original} and ConvertForm\n")
        print(f"| Batch | {original} | ConvertForm | Faster | Output size | Quality ({original}) | Quality (ConvertForm) |")
        print("|---|---:|---:|---:|---|---|---|")
        for r in items:
            if r["original_files"] == 0 and r["convertform_files"] > 0:
                speed, original_time = "only ConvertForm converts these", "fails every file"
            else:
                speed = f"**{r['speedup']:.2f}x**" if r["speedup"] else "-"
                original_time = f"{r['original_s']:.2f} s"
            size = f"{r['original_mb']} / {r['convertform_mb']} MB"
            qo, qc = quality_cells(group, r.get("quality"))
            print(f"| {r['case']} | {original_time} | {r['convertform_s']:.2f} s | {speed} | {size} | {qo} | {qc} |")
        print()


if __name__ == "__main__":
    main()

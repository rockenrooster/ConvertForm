"""Turns bench.py's JSON results into the tables of docs/BENCHMARKS.md and README.md.

  python tools/bench/report.py results-images.json results-audio.json results-video.json > table.md"""
import json
import sys


def main():
    rows = []
    for path in sys.argv[1:]:
        rows += json.load(open(path, encoding="utf-8"))
    groups = {}
    for row in rows:
        groups.setdefault((row["group"], row["original"]), []).append(row)
    for (group, original), items in groups.items():
        print(f"### {group}: {original} against ConvertForm\n")
        print(f"| Batch | {original} | ConvertForm | Faster | Output ({original} / ConvertForm) |")
        print("|---|---:|---:|---:|---|")
        for r in items:
            if r["original_files"] == 0 and r["convertform_files"] > 0:
                speed = "only ConvertForm converts these"
                original_time = "failed every file"
            else:
                speed = f"**{r['speedup']:.1f}x**" if r["speedup"] else "-"
                original_time = f"{r['original_s']:.2f} s"
            outputs = f"{r['original_files']} files, {r['original_mb']} MB / {r['convertform_files']} files, {r['convertform_mb']} MB"
            print(f"| {r['case']} | {original_time} | {r['convertform_s']:.2f} s | {speed} | {outputs} |")
        print()


if __name__ == "__main__":
    main()

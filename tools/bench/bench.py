r"""ConvertForm against the programs it replaces, on the same PC, inputs and settings.

Each case runs the original and ConvertForm alternately (original, ConvertForm, original, ...) so both see the same
machine conditions, each into an empty output folder, and reports the median wall time of the whole batch.

  python tools/bench/bench.py --only images|audio|video --runs 3 --out results.json [--quality]

With --quality, each case's outputs from both programs are also scored against the sources: images by quality.py,
audio by audio_quality.py, video by video_quality.py.

Originals:
  - Resizer3: tools/bench/Resizer3Bench (its ConversionPipeline.cs with its own worker threading)
  - AudioConverter: tools/bench/AudioConverterBench (its FFmpegConverter.cs with its own producer/consumers)
  - VidCoder: HandBrakeCLI, VidCoder's encoding engine, one file at a time (VidCoder's default)
Paths come from environment variables (see CONFIG below); by default everything is under %TEMP%\convertform-bench:
corpus\jpeg24 (24-MP JPEGs), corpus\heic, corpus\png, corpus\songs (FLAC), corpus\smallwav, corpus\video1080, and the
originals' builds under bench\ and handbrake\."""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import audio_quality  # noqa: E402
import quality  # noqa: E402
import video_quality  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
SCRATCH = Path(os.environ.get("BENCH_SCRATCH", Path(tempfile.gettempdir()) / "convertform-bench"))
CONFIG = {
    "convertform": os.environ.get("BENCH_CONVERTFORM", str(ROOT / "target" / "release" / "ConvertForm.exe")),
    "resizer3": os.environ.get("BENCH_RESIZER3", str(SCRATCH / "bench" / "resizer3" / "Resizer3Bench.exe")),
    "audioconverter": os.environ.get("BENCH_AUDIOCONVERTER", str(SCRATCH / "bench" / "audioconverter" / "AudioConverterBench.exe")),
    "handbrake": os.environ.get("BENCH_HANDBRAKE", str(SCRATCH / "handbrake" / "cli" / "HandBrakeCLI.exe")),
    "jpeg24": os.environ.get("BENCH_JPEG24", str(SCRATCH / "corpus" / "jpeg24")),
    "heic": os.environ.get("BENCH_HEIC", str(SCRATCH / "corpus" / "heic")),
    "png": os.environ.get("BENCH_PNG", str(SCRATCH / "corpus" / "png")),
    "songs": os.environ.get("BENCH_SONGS", str(SCRATCH / "corpus" / "songs")),
    "smallwav": os.environ.get("BENCH_SMALLWAV", str(SCRATCH / "corpus" / "smallwav")),
    "video": os.environ.get("BENCH_VIDEO", str(SCRATCH / "corpus" / "video1080")),
    "formats": os.environ.get("BENCH_FORMATS", str(SCRATCH / "corpus" / "formats")),
    "songformats": os.environ.get("BENCH_SONGFORMATS", str(SCRATCH / "corpus" / "songformats")),
}
OUT = SCRATCH / "bench-out"


def run(cmd, out_dir):
    shutil.rmtree(out_dir, ignore_errors=True)
    out_dir.mkdir(parents=True, exist_ok=True)
    start = time.perf_counter()
    proc = subprocess.run(cmd, capture_output=True, text=True, errors="replace")
    seconds = time.perf_counter() - start
    if proc.returncode not in (0, 1):
        print("   FAILED:", " ".join(map(str, cmd))[:300], "\n", proc.stdout[-800:], proc.stderr[-800:], file=sys.stderr)
    files = [p for p in out_dir.rglob("*") if p.is_file()]
    return seconds, len(files), sum(p.stat().st_size for p in files), proc


def cf(inputs, *options):
    return [CONFIG["convertform"], "convert", *inputs, "--defaults", "--quiet", "--existing", "replace", "--layout", "flat", *options]


def image_cases():
    j, h, p = CONFIG["jpeg24"], CONFIG["heic"], CONFIG["png"]
    r3 = lambda src, *a: [CONFIG["resizer3"], src, "{out}", *map(str, a)]
    return [
        # name, original command, ConvertForm command; "{out}" is the output folder.
        ("JPEG to JPEG q90, same size (120 x 24 MP)", r3(j, "jpg", 90, 100, 0, 0, 2, 6), cf([j], "--out", "{out}", "--image-format", "jpg", "--quality", "90"), j),
        ("JPEG to JPEG q85, fit 1080p (120 x 24 MP)", r3(j, "jpg", 85, 100, 1920, 1080, 2, 6), cf([j], "--out", "{out}", "--image-format", "jpg", "--quality", "85", "--fit", "1920x1080"), j),
        ("JPEG to WebP q85, fit 4K, effort 2 (Resizer3's Optimized)", r3(j, "webp", 85, 100, 3840, 2160, 2, 6), cf([j], "--out", "{out}", "--image-format", "webp", "--quality", "85", "--fit", "3840x2160", "--webp-effort", "2"), j),
        ("JPEG to PNG, 50%, level 6", r3(j, "png", 85, 50, 0, 0, 2, 6), cf([j], "--out", "{out}", "--image-format", "png", "--percent", "50", "--png-level", "6"), j),
        ("PNG to WebP q85, effort 2 (40 x 6 MP)", r3(p, "webp", 85, 100, 0, 0, 2, 6), cf([p], "--out", "{out}", "--image-format", "webp", "--quality", "85", "--webp-effort", "2"), p),
        ("HEIC to JPEG q90 (24 x 12 MP)", r3(h, "jpg", 90, 100, 0, 0, 2, 6), cf([h], "--out", "{out}", "--image-format", "jpg", "--quality", "90"), None),
        ("JPEG to TIFF, 25%", r3(j, "tiff", 85, 25, 0, 0, 2, 6), cf([j], "--out", "{out}", "--image-format", "tiff", "--percent", "25"), j),
        ("JPEG to GIF, 25%", r3(j, "gif", 85, 25, 0, 0, 2, 6), cf([j], "--out", "{out}", "--image-format", "gif", "--percent", "25"), j),
        ("JPEG to BMP, 25%", r3(j, "bmp", 85, 25, 0, 0, 2, 6), cf([j], "--out", "{out}", "--image-format", "bmp", "--percent", "25"), j),
        ("JPEG to ICO", r3(j, "ico", 85, 100, 0, 0, 2, 6), cf([j], "--out", "{out}", "--image-format", "ico"), j),
    ] + [
        # Every other input Resizer3 reads (corpus.py formats: 40 photo-like 12-MP pictures each), to JPEG q90.
        (f"{label} to JPEG q90 (40 x 12 MP)", r3(src, "jpg", 90, 100, 0, 0, 2, 6), cf([src], "--out", "{out}", "--image-format", "jpg", "--quality", "90"), None)
        for label, src in (("PNG", "png"), ("WebP", "webp"), ("TIFF", "tif"), ("BMP", "bmp"), ("GIF", "gif"), ("AVIF", "avif"), ("JPEG XL", "jxl"))
        for src in [str(Path(CONFIG["formats"]) / src)]
    ]


def audio_cases():
    s, w = CONFIG["songs"], CONFIG["smallwav"]
    ac = lambda src, fmt, kbps, bits: [CONFIG["audioconverter"], src, "{out}", fmt, str(kbps), str(bits)]
    return [
        ("FLAC songs to MP3 320 kbps", ac(s, "mp3", 320, 16), cf([s], "--out", "{out}", "--audio-format", "mp3", "--bitrate", "320"), s),
        ("FLAC songs to AAC 256 kbps", ac(s, "aac", 256, 16), cf([s], "--out", "{out}", "--audio-format", "aac", "--bitrate", "256"), s),
        ("FLAC songs to Opus 128 kbps", ac(s, "opus", 128, 16), cf([s], "--out", "{out}", "--audio-format", "opus", "--bitrate", "128"), s),
        ("FLAC songs to Ogg Vorbis", ac(s, "ogg", 192, 16), cf([s], "--out", "{out}", "--audio-format", "ogg", "--vorbis-q", "6"), s),
        ("FLAC songs to FLAC (re-encoded)", ac(s, "flac", 128, 16), cf([s], "--out", "{out}", "--audio-format", "flac", "--bits", "16", "--no-copy"), s),
        ("FLAC songs to WAV 16-bit", ac(s, "wav", 128, 16), cf([s], "--out", "{out}", "--audio-format", "wav", "--bits", "16"), s),
        ("400 short WAVs to MP3 320 kbps", ac(w, "mp3", 320, 16), cf([w], "--out", "{out}", "--audio-format", "mp3", "--bitrate", "320"), w),
    ] + [
        # Every other input format (corpus.py formats: the 40 songs in each), each to another output.
        (f"{label} songs to {name}", ac(src, fmt, kbps, 16), cf([src], "--out", "{out}", "--audio-format", fmt, *extra), src)
        for label, folder, name, fmt, kbps, extra in (
            ("MP3", "mp3", "AAC 256 kbps", "aac", 256, ["--bitrate", "256"]),
            ("AAC (M4A)", "m4a", "MP3 320 kbps", "mp3", 320, ["--bitrate", "320"]),
            ("WAV", "wav", "FLAC", "flac", 128, ["--bits", "16"]),
            ("Ogg Vorbis", "ogg", "Opus 128 kbps", "opus", 128, ["--bitrate", "128"]),
            ("Opus", "opus", "Ogg Vorbis", "ogg", 192, ["--vorbis-q", "6"]),
        )
        for src in [str(Path(CONFIG["songformats"]) / folder)]
    ]


def handbrake_batch(preset, folder):
    """VidCoder's default: one encode at a time, each file in turn."""
    files = sorted(Path(folder).glob("*.mp4"))
    return [sys.executable, __file__, "--handbrake-batch", preset, folder, "{out}"], files


def video_cases():
    """HandBrake's presets as they are (HandBrakeCLI --preset-export), and ConvertForm set the same way, with the same
    extra encoder options (VideoOptionExtra) and quality."""
    v = CONFIG["video"]
    hb = lambda preset: [sys.executable, os.path.abspath(__file__), "--handbrake-batch", preset, v, "{out}"]
    x265_extra = "strong-intra-smoothing=0:rect=0:aq-mode=1:rd=4:psy-rd=0.75:psy-rdoq=4.0:rdoq-level=1:rskip=2"
    av1_extra = "enable-variance-boost=1:enable-qm=1:ac-bias=1:tf-strength=1:qp-scale-compress-strength=1:sharpness=1:keyint=10s"
    return [
        # x264 fast, RF 22, level 4.0 (its bitrate cap), up to 1080p30, AAC 160 stereo, MP4.
        ("6 clips, Fast 1080p30 (H.264, HandBrake's default)", hb("Fast 1080p30"), cf([v], "--out", "{out}", "--preset", "fast1080")),
        # x265 10-bit slow with HandBrake's options, RF 22, up to 1080p30, AAC 160 stereo, MKV.
        ("6 clips, H.265 MKV 1080p30 (10-bit, slow)", hb("H.265 MKV 1080p30"),
         cf([v], "--out", "{out}", "--preset", "fast1080", "--codec", "h265", "--speed", "4", "--crf", "22", "--ten-bit", "--container", "mkv",
            "--encoder-params", x265_extra)),
        # SVT-AV1 10-bit preset 4 with HandBrake's options, CRF 35, up to 2160p60, Opus 160 stereo, MKV.
        ("6 clips, AV1 MKV 2160p60 4K (10-bit, preset 4)", hb("AV1 MKV 2160p60 4K"),
         cf([v], "--out", "{out}", "--preset", "fast1080", "--codec", "av1", "--crf", "35", "--speed", "5", "--ten-bit", "--container", "mkv",
            "--max", "3840x2160", "--video-audio", "opus", "--video-audio-bitrate", "160", "--encoder-params", av1_extra)),
        # The graphics card (AMD VCN on the benchmark PC): HandBrake's VCN presets, ConvertForm's graphics-card preset
        # set the same way (quality, speed "balanced", size limit, AAC 160 stereo, MP4).
        ("6 clips, H.265 VCN 1080p (AMD graphics card)", hb("H.265 VCN 1080p"),
         cf([v], "--out", "{out}", "--preset", "gpu", "--accel", "amd", "--codec", "h265", "--eight-bit", "--crf", "25", "--speed", "3",
            "--max", "1920x1080", "--video-audio", "aac", "--video-audio-bitrate", "160")),
        ("6 clips, AV1 VCN 2160p 4K (AMD graphics card, 10-bit)", hb("AV1 VCN 2160p 4K"),
         cf([v], "--out", "{out}", "--preset", "gpu", "--accel", "amd", "--codec", "av1", "--ten-bit", "--crf", "24", "--speed", "3",
            "--max", "3840x2160", "--video-audio", "aac", "--video-audio-bitrate", "160")),
    ]


def handbrake_batch_main(preset, folder, out):
    for clip in sorted(Path(folder).glob("*.mp4")):
        target = Path(out) / (clip.stem + (".mkv" if "MKV" in preset else ".mp4"))
        subprocess.run([CONFIG["handbrake"], "-i", str(clip), "-o", str(target), "--preset", preset], capture_output=True)


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--handbrake-batch":
        handbrake_batch_main(sys.argv[2], sys.argv[3], sys.argv[4])
        return
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", choices=["images", "audio", "video"], action="append")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--case", help="only cases whose name contains this")
    parser.add_argument("--out", default=str(SCRATCH / "bench-results.json"))
    parser.add_argument("--quality", action="store_true", help="score both programs' outputs against the sources")
    parser.add_argument("--settle", type=float, default=0.0,
                        help="seconds to wait before each run, so the system has written out the previous run's files")
    args = parser.parse_args()
    groups = args.only or ["images", "audio", "video"]
    cases = []
    if "images" in groups:
        cases += [("Images", "Resizer3", *c) for c in image_cases()]
    if "audio" in groups:
        cases += [("Audio", "AudioConverter", *c) for c in audio_cases()]
    if "video" in groups:
        cases += [("Video", "VidCoder (HandBrake engine)", *c, CONFIG["video"]) for c in video_cases()]
    if args.case:
        cases = [c for c in cases if args.case.lower() in c[2].lower()]
    results = []
    for group, original, name, original_cmd, ours_cmd, source in cases:
        times = {"original": [], "convertform": []}
        sizes = {}
        for run_index in range(args.runs):
            for who, cmd in (("original", original_cmd), ("convertform", ours_cmd)):
                out_dir = OUT / who
                command = [str(part).replace("{out}", str(out_dir)) for part in cmd]
                if args.settle > 0:
                    shutil.rmtree(out_dir, ignore_errors=True)
                    time.sleep(args.settle)
                seconds, count, size, proc = run(command, out_dir)
                times[who].append(seconds)
                sizes[who] = (count, size)
        o, c = statistics.median(times["original"]), statistics.median(times["convertform"])
        result = {
            "group": group,
            "case": name,
            "original": original,
            "original_s": round(o, 3),
            "convertform_s": round(c, 3),
            "speedup": round(o / c, 2) if c > 0 else None,
            "original_runs": [round(t, 3) for t in times["original"]],
            "convertform_runs": [round(t, 3) for t in times["convertform"]],
            "original_files": sizes["original"][0],
            "convertform_files": sizes["convertform"][0],
            "original_mb": round(sizes["original"][1] / 1048576, 1),
            "convertform_mb": round(sizes["convertform"][1] / 1048576, 1),
        }
        if args.quality and source:
            outputs = {"original": OUT / "original", "convertform": OUT / "convertform"}
            if group == "Images":
                result["quality"] = quality.evaluate(source, outputs)
            elif group == "Audio":
                result["quality"] = audio_quality.evaluate(CONFIG["convertform"], source, outputs)
            else:
                result["quality"] = video_quality.evaluate(CONFIG["convertform"], source, outputs)
        results.append(result)
        print(f"{group:6} {name:60} {original}: {o:7.2f} s  ConvertForm: {c:7.2f} s  x{result['speedup']}  "
              f"files {result['original_files']}/{result['convertform_files']}  MB {result['original_mb']}/{result['convertform_mb']}", flush=True)
        if result.get("quality"):
            print("         quality:", json.dumps(result["quality"]), flush=True)
        Path(args.out).write_text(json.dumps(results, indent=2))
    shutil.rmtree(OUT, ignore_errors=True)


if __name__ == "__main__":
    main()

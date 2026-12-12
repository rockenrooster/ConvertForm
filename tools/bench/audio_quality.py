"""Output quality of two audio converters on the same inputs.

  python tools/bench/audio_quality.py --source DIR --out NAME=DIR --out NAME=DIR [--sample 8] [--exe ConvertForm.exe]

Each output is decoded (by the ffmpeg built into ConvertForm.exe) to 32-bit float at the source's sample rate and
channel count and compared with the source decoded the same way:
  - "exact": the samples equal the source's (lossless formats must be; 16-bit sources compared at 16-bit)
  - SNR in dB against the source (higher is better; lossy encoders at the same settings score alike)
  - whether the converters' outputs decode to the same samples as each other"""
import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

import numpy as np

AUDIO = {".flac", ".wav", ".mp3", ".m4a", ".aac", ".ogg", ".opus", ".wma", ".aiff", ".aif", ".alac", ".mka"}


def wav_samples(data, channels):
    """The samples of a 32-bit PCM WAV as float (frames x channels), from its data chunk."""
    at = 12
    while at + 8 <= len(data):
        chunk, size = data[at:at + 4], int.from_bytes(data[at + 4:at + 8], "little")
        if chunk == b"data":
            body = data[at + 8:at + 8 + size] if size not in (0, 0xFFFFFFFF) else data[at + 8:]
            samples = np.frombuffer(body[: len(body) // 4 * 4], dtype="<i4").astype(np.float64) / 2147483648.0
            return samples[: len(samples) // channels * channels].reshape(-1, channels)
        at += 8 + size + (size & 1)
    return np.zeros((0, channels))


def decode(exe, path, rate=None, channels=None):
    """Samples (frames x channels) at the given rate and channel count (the stream's own when not given)."""
    env = dict(os.environ, CONVERTFORM_FFMPEG="1")
    if rate is None:
        probe = subprocess.run([exe, "-hide_banner", "-i", str(path)], capture_output=True, text=True, errors="replace", env=env)
        line = next((l for l in probe.stderr.splitlines() if "Audio:" in l), "")
        rate = int(next((p.strip().split()[0] for p in line.split(",") if "Hz" in p), "48000"))
        channels = 1 if " mono" in line else 6 if "5.1" in line else 8 if "7.1" in line else 2
    # The build has no raw PCM muxer: 32-bit WAV to the pipe.
    out = subprocess.run([exe, "-hide_banner", "-v", "error", "-i", str(path), "-map", "0:a:0", "-c:a", "pcm_s32le", "-f", "wav",
                          "-ac", str(channels), "-ar", str(rate), "-"], capture_output=True, env=env)
    return wav_samples(out.stdout, channels), rate, channels


def snr(reference, test):
    n = min(len(reference), len(test))
    if n == 0:
        return None
    ref, tst = reference[:n].astype(np.float64), test[:n].astype(np.float64)
    noise = np.sum((ref - tst) ** 2)
    return 99.0 if noise == 0 else float(10 * np.log10(np.sum(ref ** 2) / noise))


def find_output(folder, stem):
    for path in sorted(Path(folder).rglob("*")):
        if path.is_file() and path.stem.lower() == stem.lower() and path.suffix.lower() in AUDIO:
            return path
    return None


def evaluate(exe, source_dir, outputs, sample=8):
    sources = sorted(p for p in Path(source_dir).rglob("*") if p.suffix.lower() in AUDIO)
    step = max(1, len(sources) // sample)
    rows = {name: [] for name in outputs}
    same = []
    for source in sources[::step][:sample]:
        reference, rate, channels = decode(exe, source)
        decoded = {}
        for name, folder in outputs.items():
            path = find_output(folder, source.stem)
            if path is None:
                continue
            samples, _, _ = decode(exe, path, rate, channels)
            decoded[name] = samples
            n = min(len(reference), len(samples))
            # Exact at 16 bits (the sources are 16-bit; a 24-bit source compared at 16 bits too).
            exact = n > 0 and abs(len(reference) - len(samples)) <= 1 and bool(np.array_equal(np.round(reference[:n] * 32768), np.round(samples[:n] * 32768)))
            rows[name].append({"snr": snr(reference, samples), "exact": exact, "length_diff": len(samples) - len(reference)})
        if len(decoded) == len(outputs) == 2:
            a, b = list(decoded.values())
            n = min(len(a), len(b))
            same.append(len(a) == len(b) and bool(np.array_equal(a[:n], b[:n])))
    summary = {}
    for name, r in rows.items():
        if not r:
            summary[name] = None
            continue
        snrs = [x["snr"] for x in r if x["snr"] is not None]
        summary[name] = {
            "files": len(r),
            "exact": sum(x["exact"] for x in r),
            "snr_db": round(float(np.mean(snrs)), 2) if snrs else None,
            "length_diff_max": max(abs(x["length_diff"]) for x in r),
        }
    summary["identical_outputs"] = f"{sum(same)}/{len(same)}"
    return summary


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", required=True)
    parser.add_argument("--out", action="append", required=True, help="NAME=DIR")
    parser.add_argument("--sample", type=int, default=8)
    parser.add_argument("--exe", default=str(Path(__file__).resolve().parents[2] / "target" / "release" / "ConvertForm.exe"))
    args = parser.parse_args()
    summary = evaluate(args.exe, args.source, dict(item.split("=", 1) for item in args.out), args.sample)
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    sys.exit(main())

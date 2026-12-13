r"""Builds bench.py's corpora (BENCH_SCRATCH, by default %TEMP%\convertform-bench).

  python tools/bench/corpus.py audio <music folder>
  python tools/bench/corpus.py images
  python tools/bench/corpus.py video

audio, with ConvertForm's own ffmpeg (CONVERTFORM_FFMPEG=1):
  corpus\songs: every track as 48 kHz 16-bit FLAC (level 5), repeated under new names up to 40 files.
  corpus\smallwav: 400 WAVs of 5 s (44.1 kHz 16-bit stereo) cut from those tracks.
images, random noise (the worst case for every decoder and encoder; numpy and Pillow):
  corpus\jpeg24: 120 JPEGs of 6000x4000 (quality 90).
  corpus\png: 40 PNGs of 3000x2000.
  HEIC pictures (corpus\heic) cannot be made here: copy phone photos there.
video, with an ffmpeg on PATH (its lavfi test sources; ConvertForm's ffmpeg has none):
  corpus\video1080: 6 clips of 20 s, 1080p30, heavy grain, H.264 at about 97 Mbit/s, AAC stereo."""
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bench import CONFIG  # noqa: E402

SONGS, SMALL_WAVS, SMALL_SECONDS = 40, 400, 5
MUSIC = {".flac", ".mp3", ".wav", ".m4a", ".ogg", ".opus", ".aiff", ".wma"}


def ffmpeg(*args):
    env = dict(os.environ, CONVERTFORM_FFMPEG="1")
    subprocess.run([CONFIG["convertform"], "-v", "error", "-y", *map(str, args)], env=env, check=True)


def noise_picture(job):
    import numpy as np
    from PIL import Image

    path, size, seed = job
    pixels = np.random.default_rng(seed).integers(0, 256, (size[1], size[0], 3), dtype=np.uint8)
    picture = Image.fromarray(pixels)
    if path.suffix == ".jpg":
        picture.save(path, quality=90)
    else:
        picture.save(path, compress_level=1)


def images():
    from concurrent.futures import ProcessPoolExecutor

    jobs = []
    for key, count, size, ext in (("jpeg24", 120, (6000, 4000), ".jpg"), ("png", 40, (3000, 2000), ".png")):
        folder = Path(CONFIG[key])
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        jobs += [(folder / f"{i:03d}{ext}", size, len(jobs) + i) for i in range(count)]
    with ProcessPoolExecutor() as pool:
        list(pool.map(noise_picture, jobs))
    print(f"{len(jobs)} pictures in {Path(CONFIG['jpeg24']).parent}")


def video():
    folder = Path(CONFIG["video"])
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    sources = ["testsrc2", "mandelbrot", "gradients=speed=0.02", "smptehdbars", "testsrc2=alpha=0", "cellauto=rule=110"]
    for i, source in enumerate(sources):
        picture = f"{source}{':' if '=' in source else '='}size=1920x1080:rate=30"
        grain = "scale=1920:1080,format=yuv420p,noise=alls=24:allf=t+u"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", f"sine=frequency={220 * (i + 1)}:sample_rate=48000",
                        "-t", "20", "-vf", grain, "-c:v", "libx264", "-preset", "fast", "-b:v", "97M", "-maxrate", "110M", "-bufsize", "200M",
                        "-c:a", "aac", "-b:a", "192k", "-ac", "2", folder / f"clip{i + 1}.mp4"], check=True)
    print(f"{len(sources)} clips in {folder}")


def audio(music):
    tracks = sorted(p for p in Path(music).iterdir() if p.suffix.lower() in MUSIC)
    if not tracks:
        sys.exit(f"no music in {music}")
    songs, small = Path(CONFIG["songs"]), Path(CONFIG["smallwav"])
    for folder in (songs, small):
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
    names = [f"{i:02d}.flac" for i in range(len(tracks))]
    with ThreadPoolExecutor() as pool:
        list(pool.map(lambda job: ffmpeg("-i", job[0], "-map", "0:a:0", "-ar", 48000, "-sample_fmt", "s16", "-compression_level", 5, songs / job[1]),
                      zip(tracks, names)))
        for i in range(len(tracks), SONGS):
            shutil.copyfile(songs / names[i % len(tracks)], songs / f"{i:02d}.flac")
        cuts = [(tracks[i % len(tracks)], 20 + (i // len(tracks)) * SMALL_SECONDS, small / f"{i:03d}.wav") for i in range(SMALL_WAVS)]
        list(pool.map(lambda c: ffmpeg("-ss", c[1], "-t", SMALL_SECONDS, "-i", c[0], "-map", "0:a:0", "-ar", 44100, "-ac", 2, "-c:a", "pcm_s16le", c[2]), cuts))
    print(f"{SONGS} songs in {songs}, {SMALL_WAVS} WAVs in {small}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "audio":
        audio(sys.argv[2])
    elif len(sys.argv) == 2 and sys.argv[1] == "images":
        images()
    elif len(sys.argv) == 2 and sys.argv[1] == "video":
        video()
    else:
        sys.exit(__doc__)

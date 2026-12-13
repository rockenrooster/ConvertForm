r"""Builds bench.py's audio corpora from a folder of music, with ConvertForm's own ffmpeg (CONVERTFORM_FFMPEG=1).

  python tools/bench/corpus.py audio <music folder>

corpus\songs: every track as 48 kHz 16-bit FLAC (level 5), repeated under new names up to 40 files.
corpus\smallwav: 400 WAVs of 5 s (44.1 kHz 16-bit stereo) cut from those tracks.
The corpus folder is bench.py's (BENCH_SCRATCH, by default %TEMP%\convertform-bench)."""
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
    if len(sys.argv) != 3 or sys.argv[1] != "audio":
        sys.exit(__doc__)
    audio(sys.argv[2])

# Benchmarks

ConvertForm against the programs it replaces, on the same PC, with the same inputs and the same settings: how long
each takes for a whole batch, and how good the files it writes are.

## The programs

- **Resizer3** (images): its own conversion code, `ConversionPipeline.cs` with libvips 8.15, MagicScaler and
  libjpeg-turbo, and its own worker threads, built as a console program (`tools/bench/Resizer3Bench`).
- **AudioConverter** (audio): its `FFmpegConverter.cs` (FFmpeg 8 through FFmpeg.AutoGen) with its own producer and
  consumer threads, built as a console program (`tools/bench/AudioConverterBench`).
- **VidCoder** (video): HandBrakeCLI 1.11.2, VidCoder's encoding engine, one file at a time as VidCoder does by
  default, with HandBrake's own presets. ConvertForm is set to the same encoder settings as each preset.

## Method

- Each case runs the original and ConvertForm alternately (original, ConvertForm, original, ...), three times each,
  every run into an empty output folder; the median of each is reported. A run is the whole batch, from starting the
  program to its exit.
- Quality is measured on the outputs of the last run (`tools/bench/bench.py --quality`):
  - **Images** (`quality.py`): each output against the source brought to the output's size, resized in linear light
    with Lanczos3 from the full-resolution source. SSIM of the luma (1 is identical) and PSNR of RGB, in dB; the
    PSNR after a 3x3 blur of both, which is closer to how dithered pictures (GIF) look; and sharpness, the mean
    gradient as a share of the reference's.
  - **Audio** (`audio_quality.py`): each output decoded and compared with the decoded source: lossless outputs must
    be sample-exact; lossy outputs report their SNR, and whether the two programs' files decode to the same samples.
  - **Video** (`video_quality.py`): SSIM and PSNR of each output against its source (FFmpeg's ssim and psnr filters,
    both in 8-bit 4:2:0), and the files' sizes.
- The speed test pictures are 24-MP JPEGs of random noise: the worst case for every decoder and encoder. Noise says
  nothing about how well a picture is resized, so image quality is measured on real 12-MP photos instead.

## Results

ConvertForm 0.1.0.1 (audio: 0.1.0.2), Resizer3 3.1.6.14, AudioConverter 2.0.0, HandBrakeCLI 1.11.2. Times are whole batches; "Faster" is the original's time divided by ConvertForm's.

### Images: Resizer3

Speed, on 120 24-MP JPEGs of noise (and 40 6-MP PNGs, 24 HEICs), median of 3:

| Batch | Resizer3 | ConvertForm | Faster | Output (Resizer3 / ConvertForm) |
|---|---:|---:|---:|---|
| JPEG to JPEG q90, same size | 2.80 s | 2.57 s | **1.09x** | 1670 / 1672 MB |
| JPEG to JPEG q85, fit 1080p | 2.98 s | 2.17 s | **1.37x** | 164 / 164 MB |
| JPEG to WebP q85, fit 4K, effort 2 | 6.83 s | 6.35 s | **1.08x** | 575 / 589 MB |
| JPEG to PNG, 50%, level 6 | 12.35 s | 5.69 s | **2.17x** | 1931 / 1911 MB |
| PNG to WebP q85, effort 2 | 2.11 s | 1.77 s | **1.19x** | 172 / 172 MB |
| HEIC to JPEG q90 | fails every file | 1.89 s | only ConvertForm converts them | - / 336 MB |
| JPEG to TIFF, 25% | 2.29 s | 1.18 s | **1.95x** | 515 / 515 MB |
| JPEG to GIF, 25% | 2.44 s | 1.79 s | **1.37x** | 204 / 214 MB |
| JPEG to BMP, 25% | 5.82 s | 1.21 s | **4.83x** | 515 / 515 MB |
| JPEG to ICO | 1.55 s | 0.67 s | **2.30x** | 31 / 19 MB |

Quality, on 8 real 12-MP photos (SSIM of the luma and PSNR against the source resized in linear light; higher is
better):

| Batch | Resizer3 | ConvertForm | Output (Resizer3 / ConvertForm) |
|---|---|---|---|
| JPEG to JPEG q90, same size | 0.9751, 42.43 dB | **0.9759, 42.58 dB** | 19.0 / 19.0 MB |
| JPEG to JPEG q85, fit 1080p | 0.9666, 36.09 dB | **0.9666, 36.14 dB** | 1.93 / 1.93 MB |
| JPEG to WebP q85, fit 1080p | 0.9712, 36.82 dB | **0.9728, 36.90 dB** | 1.51 / 1.51 MB |
| JPEG to PNG, 50% | 0.9972, 45.15 dB | **0.9972, 45.15 dB** | 44.2 / **31.1** MB |
| JPEG to BMP, 25% (Resizer3: MagicScaler, sharpened) | 0.9921, 37.29 dB | **0.9926, 40.19 dB** | 17.7 / 17.7 MB |
| JPEG to GIF, 25% (Resizer3: MagicScaler) | 0.9312, 33.45 dB | **0.9685, 36.52 dB** | 3.49 / 3.80 MB |

### Audio: AudioConverter

ConvertForm 0.1.0.2, whose FFmpeg is compiled with clang. 40 FLAC songs (the 29 tracks of a music folder as 48 kHz
16-bit FLAC, 11 of them twice; 3 to 6 minutes) and 400 WAVs of 5 s, made by `tools/bench/corpus.py audio <folder>`;
median of 3 (FLAC output: median of 5, 10 s apart; WAV output: median of 7, 15 s apart, as they write 1 to 1.4 GB and
the runs otherwise wait on each other's disk writes):

| Batch | AudioConverter | ConvertForm | Faster | Quality |
|---|---:|---:|---:|---|
| FLAC songs to MP3 320 kbps | 8.25 s | 6.96 s | **1.19x** | the same files (decode to the same samples) |
| FLAC songs to AAC 256 kbps | 14.24 s | 8.88 s | **1.60x** | same SNR (20.8 dB) |
| FLAC songs to Opus 128 kbps | 5.11 s | 3.29 s | **1.55x** | same SNR (17.2 dB) |
| FLAC songs to Ogg Vorbis (ConvertForm q6, AudioConverter 192 kbps) | 7.46 s | 5.78 s | **1.29x** | same SNR (22.3 dB), same size |
| FLAC songs to FLAC | 1.92 s | 1.64 s | **1.17x** | both sample-exact |
| FLAC songs to WAV 16-bit | 13.44 s | 11.85 s | **1.13x** | both sample-exact |
| 400 short WAVs to MP3 320 kbps | 7.90 s | 2.80 s | **2.83x** | the same files |

WAV output waits on the disk in both: during these runs backup software was reading the new files, so they took
6 to 15 s instead of about 1.3 s; ConvertForm was faster in 6 of the 7 alternating pairs.

### Video: VidCoder (HandBrake)

6 clips of 20 s, 1080p30 with heavy grain (about 97 Mbit/s), one run each; HandBrake's preset against ConvertForm
set to the same encoder, settings and extra encoder options:

| Preset | HandBrake | ConvertForm | Faster | Output (HandBrake / ConvertForm) | Quality (HandBrake / ConvertForm) |
|---|---:|---:|---:|---|---|
| Fast 1080p30 (x264 fast, RF 22, level 4.0) | 56.2 s | 46.1 s | **1.22x** | 280 / 290 MB | SSIM 0.951, 26.1 dB / **0.956**, 25.3 dB |
| H.265 MKV 1080p30 (x265 10-bit slow, RF 22) | 154.7 s | 109.2 s | **1.42x** | 429 / 506 MB | SSIM 0.981, 30.2 dB / **0.986**, 30.1 dB |
| AV1 MKV 2160p60 4K (SVT-AV1 10-bit preset 4, CRF 35) | 154.8 s | 119.9 s | **1.29x** | 260 / 345 MB | SSIM 0.984, 30.7 dB / **0.990, 31.4 dB** |

HandBrake's preset includes its decomb filter, which took 52 of these 600 grainy frames per clip for interlaced and
blended them: part of why its files are smaller and further from the source. ConvertForm deinterlaces only video
marked as interlaced.

### How FFmpeg is built

FFmpeg's C compiles with clang (in MSVC mode, so the objects link into the MSVC-built program) whenever the build
machine has clang (`build.ps1` finds it; `vcpkg/ports/ffmpeg/portfile.cmake` uses it). Clang takes FFmpeg's GNU
inline assembly, which MSVC cannot (the FLAC encoder's LPC analysis, the CABAC and bit-reading helpers), and optimizes
its C as GCC does: with MSVC, FLAC output was 16% slower than AudioConverter's GCC-built FFmpeg, and MP3 and AAC were
no faster.

## The PC

AMD Ryzen 9 5950X (16 cores, 32 threads), 64 GB of memory, Windows 11.

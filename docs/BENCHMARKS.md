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

Resizer3 3.1.6.14, AudioConverter 2.0.0, HandBrakeCLI 1.11.2; ConvertForm's version is with each table. Times are whole batches; "Faster" is the original's time divided by ConvertForm's.

### Images: Resizer3

ConvertForm 0.1.0.3. Speed, on 120 24-MP JPEGs of noise (20 MB each) and 40 6-MP PNGs of noise, made by
`tools/bench/corpus.py images`; median of 3 (JPEG to JPEG at the same size: median of 5, 15 s apart, as it writes
2.5 GB and the runs otherwise wait on each other's disk writes):

| Batch | Resizer3 | ConvertForm | Faster | Output (Resizer3 / ConvertForm) |
|---|---:|---:|---:|---|
| JPEG to JPEG q90, same size | 2.85 s | 2.62 s | **1.09x** | 2463 / 2462 MB |
| JPEG to JPEG q85, fit 1080p | 3.00 s | 2.44 s | **1.23x** | 70 / 70 MB |
| JPEG to WebP q85, fit 4K, effort 2 | 6.13 s | 5.72 s | **1.07x** | 429 / 432 MB |
| JPEG to PNG, 50%, level 6 | 11.11 s | 5.46 s | **2.03x** | 1769 / 1787 MB |
| PNG to WebP q85, effort 2 | 1.96 s | 1.76 s | **1.11x** | 171 / 171 MB |
| HEIC to JPEG q90 (24 12-MP HEICs) | fails every file | 1.89 s | only ConvertForm converts them | - / 336 MB |
| JPEG to TIFF, 25% | 1.84 s | 1.49 s | **1.24x** | 515 / 515 MB |
| JPEG to GIF, 25% | 2.81 s | 1.75 s | **1.61x** | 205 / 232 MB |
| JPEG to BMP, 25% | 5.92 s | 1.53 s | **3.86x** | 515 / 515 MB |
| JPEG to ICO | 1.96 s | 1.10 s | **1.78x** | 31 / 13 MB |

Resizer3's libvips reads HEIF but has no HEVC decoder ("heif: Unsupported feature: Unsupported codec"), so it fails
every HEIC photo; ConvertForm decodes them with libheif and libde265. The HEICs (12-MP photo-like pictures written by
Windows' own HEIF encoder) are copied into corpus\heic by hand.

Since 0.1.0.9 FFmpeg's HEVC decoder reads them (libde265 only what it refuses), and phones' photos are resized and
written from their own YCbCr planes. Against 0.1.0.8, on 48 photos of 8 to 9 MP coded as phones code them (three of
Windows' wallpapers, 0.7 to 1.5 MB each, 16 times), best of 3. With an iPhone's color names in them (Display P3), 18 of
these to JPEG q85 took 0.1.0.8 9.9 s of CPU time, and take 5.1 s now (8.4 s if libheif may turn such planes into RGB and
back, as it does unless told not to).

| Batch | 0.1.0.8 | 0.1.0.9 | Faster (CPU time) | Quality against the photo (luma / color) |
|---|---:|---:|---:|---|
| HEIC to JPEG q85 | 4.89 s | 2.17 s | **2.26x** (1.82x) | 47.4 / 44.4 dB, now 47.5 / 44.5 dB |
| HEIC to JPEG q92 (4:4:4) | 3.57 s | 3.22 s | **1.11x** (1.30x) | 48.9 / 45.6 dB, now 48.9 / 46.6 dB |
| HEIC to WebP q85, effort 2 | 8.97 s | 5.71 s | **1.57x** (1.46x) | 46.2 / 44.5 dB, now 45.9 / 44.4 dB (files 0.4 to 3.5% smaller) |
| HEIC to PNG, 50%, level 1 | 3.48 s | 2.29 s | **1.52x** (1.90x) | - |

WebP's effort, on 5 of the same photos at q85, one thread each:

| Effort | Time per photo | Size against effort 4 | Luma PSNR |
|---:|---:|---:|---:|
| 1 | 0.37 s | +18.6% | 46.67 dB |
| 2 | 0.50 s | +3.8% | 46.45 dB |
| 3 | 1.48 s | -0.2% | 46.80 dB |
| 4 (default) | 1.42 s | | 46.82 dB |
| 5 | 1.57 s | -1.0% | 46.73 dB |
| 6 | 1.82 s | -3.1% | 46.71 dB |

ConvertForm 0.1.0.4, every other input Resizer3 reads, on 40 photo-like 12-MP pictures in each format (`corpus.py formats`: smooth
color fields with a pixel or two of grain, about a photo's entropy), to JPEG q90, median of 3:

| Batch | Resizer3 | ConvertForm | Faster | Output (Resizer3 / ConvertForm) |
|---|---:|---:|---:|---|
| PNG to JPEG | 1.00 s | 0.62 s | **1.63x** | 131 / 131 MB |
| WebP to JPEG | 1.84 s | 0.87 s | **2.10x** | 126 / 126 MB |
| TIFF to JPEG | 0.91 s | 0.63 s | **1.45x** | 131 / 131 MB |
| BMP to JPEG | fails every file | 0.74 s | only ConvertForm converts them | - / 131 MB |
| GIF to JPEG | 1.34 s | 1.18 s | **1.13x** | 177 / 176 MB |
| AVIF to JPEG | 2.69 s | 0.96 s | **2.80x** | 82 / 82 MB |
| JPEG XL to JPEG | fails every file | 1.15 s | only ConvertForm converts them | - / 131 MB |

Resizer3's libvips has no loader for BMP or JPEG XL ("not in a known format"), though Resizer3's file filter accepts
them.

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

ConvertForm 0.1.0.4, every other input format, the same 40 songs in each (`corpus.py formats`), each to another output, median of 3 (WAV
to FLAC: 10 s apart):

| Batch | AudioConverter | ConvertForm | Faster | Quality |
|---|---:|---:|---:|---|
| MP3 songs to AAC 256 kbps | 14.28 s | 9.46 s | **1.51x** | same SNR (19.4 dB) |
| AAC (M4A) songs to MP3 320 kbps | 7.90 s | 6.12 s | **1.29x** | same SNR (30.4 dB) |
| WAV songs to FLAC | 1.47 s | 1.15 s | **1.28x** | both sample-exact |
| Ogg Vorbis songs to Opus 128 kbps | 4.57 s | 3.08 s | **1.48x** | same SNR (17.4 dB) |
| Opus songs to Ogg Vorbis | 7.57 s | 5.46 s | **1.38x** | same SNR (22.1 dB), same size |

WAV output waits on the disk in both: during these runs backup software was reading the new files, so they took
6 to 15 s instead of about 1.3 s; ConvertForm was faster in 6 of the 7 alternating pairs.

### Video: VidCoder (HandBrake)

ConvertForm 0.1.0.4, HandBrakeCLI 1.11.2. 6 clips of 20 s, 1080p30 with heavy grain (about 95 Mbit/s), made by
`tools/bench/corpus.py video`; one run each. HandBrake's preset against ConvertForm set to the same encoder, settings
and extra encoder options; the graphics-card rows use the AMD Radeon RX 9070 XT (VCN) in both:

| Preset | HandBrake | ConvertForm | Faster | Output (HandBrake / ConvertForm) | Quality (HandBrake / ConvertForm) |
|---|---:|---:|---:|---|---|
| Fast 1080p30 (x264 fast, RF 22, level 4.0) | 78.5 s | 53.1 s | **1.48x** | 270 / 278 MB | SSIM 0.742, 25.1 dB / 0.726, **32.6 dB** |
| H.265 MKV 1080p30 (x265 10-bit slow, RF 22) | 211.4 s | 160.9 s | **1.31x** | 649 / **437** MB | SSIM 0.703, 25.2 dB / **0.760, 33.5 dB** |
| AV1 MKV 2160p60 4K (SVT-AV1 10-bit preset 4, CRF 35) | 293.1 s | 238.0 s | **1.23x** | 322 / 434 MB | SSIM 0.682, 25.1 dB / **0.795, 34.1 dB** |
| H.265 VCN 1080p (graphics card, QP 25) | 40.7 s | 14.4 s | **2.83x** | 901 / **884** MB | SSIM 0.876, 27.4 dB / **0.881, 36.3 dB** |
| AV1 VCN 2160p 4K (graphics card, 10-bit, QP 120) | 40.4 s | 13.7 s | **2.94x** | 93 / **81** MB | SSIM 0.673, 26.7 dB / **0.677, 32.7 dB** |

The same five presets on clean video (`corpus.py video clean`: the same six pictures without grain, about
40 Mbit/s, from a still test pattern to a busy fractal), one run each:

| Preset | HandBrake | ConvertForm | Faster | Output (HandBrake / ConvertForm) | Quality (HandBrake / ConvertForm) |
|---|---:|---:|---:|---|---|
| Fast 1080p30 (x264) | 32.6 s | 21.9 s | **1.49x** | 69 / 74 MB | SSIM 0.985, 31.7 dB / **0.997, 48.2 dB** |
| H.265 MKV 1080p30 (x265 10-bit slow) | 96.1 s | 65.3 s | **1.47x** | 76 / **76** MB | SSIM 0.985, 33.9 dB / **0.997, 51.0 dB** |
| AV1 MKV 2160p60 4K (SVT-AV1 10-bit preset 4) | 125.8 s | 77.9 s | **1.62x** | 59 / **54** MB | SSIM 0.985, 34.1 dB / **0.997, 52.3 dB** |
| H.265 VCN 1080p (graphics card) | 24.1 s | 8.9 s | **2.69x** | 104 / **95** MB | SSIM 0.987, 31.9 dB / **0.998, 51.3 dB** |
| AV1 VCN 2160p 4K (graphics card, 10-bit) | 22.5 s | 10.0 s | **2.25x** | 68 / **66** MB | SSIM 0.987, 31.5 dB / **0.994, 47.3 dB** |

The graphics-card rows are on the benchmark PC's AMD card; NVIDIA and Intel encoders use the same settings and the
same decoding default, but were not measured here.

HandBrake's presets include its comb detection and decomb filter, which took 596 of these 600 grainy progressive
frames per clip for interlaced and deinterlaced them: the main reason its files are further from the source (the
PSNR) and part of its time. ConvertForm deinterlaces only video marked as interlaced. HandBrake 1.11.2 has SVT-AV1
4.1.0, ConvertForm 3.1.2.

On the graphics card, ConvertForm decodes on the processor (decoding on the card and bringing every picture back for
the filters made the same encodes 2.8 times slower) and runs two encodes at once.

### How FFmpeg is built

FFmpeg's C compiles with clang (in MSVC mode, so the objects link into the MSVC-built program) whenever the build
machine has clang (`build.ps1` finds it; `vcpkg/ports/ffmpeg/portfile.cmake` uses it). Clang takes FFmpeg's GNU
inline assembly, which MSVC cannot (the FLAC encoder's LPC analysis, the CABAC and bit-reading helpers), and optimizes
its C as GCC does: with MSVC, FLAC output was 16% slower than AudioConverter's GCC-built FFmpeg, and MP3 and AAC were
no faster.

## Stability

`tools/gui-soak.ps1` drives the window through `corpus.py soak`: 3024 files (1500 JPEGs and 300 PNGs of 1.1 to 6 MP,
1200 songs as WAV, FLAC and M4A, 24 clips in MP4, MKV, WebM, MOV, TS and AVI with H.264, H.265, VP9, MPEG-4 and
MPEG-2) added as one folder, each tab converted twice in one session with the defaults (ConvertForm 0.1.0.4):

| Tab | Files | Time (round 1 / 2) | Peak memory | Memory after | Slowest answer of the window |
|---|---:|---:|---:|---:|---:|
| Images (to WebP) | 1800 | 66.9 / 70.4 s | 3.6 / 3.2 GB | 240 / 273 MB | 32 ms |
| Audio (to MP3) | 1200 | 8.2 / 8.2 s | 315 / 354 MB | 259 / 298 MB | 35 ms |
| Video (H.265) | 24 | 41.0 / 41.9 s | 276 / 290 MB | 276 / 289 MB | 59 ms |

Every file was converted in both rounds and no temporary file was left; memory settled after each batch and did not
grow from one round to the next; the window answered UI Automation within 59 ms while it worked.

At scale, the same script on 20,000 small JPEGs (640x480, in 20 folders) added as one folder and converted twice:
122.6 s and 82.1 s, all 20,000 outputs each time, peak memory 298 and 328 MB, settled at 289 MB, the window answering
within 66 ms with all 20,000 files in its list. Sampled outputs
decode. Also checked: file and folder names in Cyrillic, Japanese and emoji 480 characters deep; 21 damaged, truncated
or empty files (each reported, the rest of the batch unharmed; a truncated FLAC or MKV converts what is readable, with
a note); command-line output piped into a reader that stops early.

## The PC

AMD Ryzen 9 5950X (16 cores, 32 threads), 64 GB of memory, Windows 11.

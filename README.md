<p align="center">
  <img src="crates/cf-app/assets/icon.png" width="104" alt="ConvertForm">
</p>

<h1 align="center">ConvertForm</h1>

<p align="center">
  <b>Images, audio and video, converted in batches. Every core busy.</b><br>
  One small Windows program with nothing else to install: drop files or folders, pick a preset, press Convert.
</p>

<p align="center">
  <a href="https://github.com/rockenrooster/ConvertForm/releases/latest"><img alt="Download the latest release" src="https://img.shields.io/github/v/release/rockenrooster/ConvertForm?label=download&color=5c7cff"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-2dd4bf">
  <a href="LICENSE"><img alt="GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-a86cff"></a>
</p>

<p align="center">
  <img src="docs/images/video-batch.png" width="860" alt="ConvertForm converting six video clips, two at once, with the H.265 preset's settings beside the list">
</p>

ConvertForm does the work of three tools in one window: a batch image converter and resizer (it replaces
[Resizer3](https://github.com/rockenrooster/Resizer3)), a batch audio converter (it replaces
[AudioConverter](https://github.com/rockenrooster/AudioConverter)) and a video converter in the spirit of VidCoder and
HandBrake. It is written in Rust, with FFmpeg 8, x264, x265, SVT-AV1, libjpeg-turbo, libwebp, libheif, libavif and
libjxl compiled into the one executable.

## What it does

**Images** — JPEG, PNG, WebP, HEIC/HEIF, AVIF, JPEG XL, TIFF, GIF, BMP, ICO, TGA, QOI and PNM in; JPEG, WebP,
JPEG XL, PNG, TIFF, BMP, GIF and multi-size ICO out.
- Resize by percentage, to fit a box (4K, 1440p, 1080p, 720p or your own), by the longest side, width or height. Never
  enlarges unless asked. Phone photos turned by EXIF are measured and saved upright.
- EXIF, XMP, IPTC and color profiles are kept (or only the color profile, or nothing); the GPS location can be removed.
- Animated GIFs stay animated in WebP.
- JPEGs become JPEG XL without any loss (about 20% smaller, the original rebuildable bit for bit).
- Quick choices: *Web* (WebP, 4K), *Share* (JPEG, 2048 px), *Lossless* (PNG), *Archive* (JPEG XL), *Icons* (ICO).

**Audio** — anything FFmpeg reads, and the sound of video files, to MP3, AAC, Opus, Vorbis, FLAC, ALAC, WAV, AIFF or
WMA.
- Tags and cover art come along. A file already in the target format (and not above the bitrate asked for) is copied,
  not re-encoded: no generation loss.
- Sample rate, channels, bit depth; loudness evened out to -14, -16 or -23 LUFS (EBU R128, measured first, true
  peak kept under -1 dBTP).
- Quick choices: *MP3 V0*, *MP3 320*, *AAC 256*, *Opus 160*, *FLAC*, *Podcast*.

**Video** — VidCoder-style presets, then every setting under them.
- H.264, H.265 (10-bit keeps HDR), AV1 (SVT-AV1) and VP9 on the processor, or the graphics card's encoder (NVIDIA
  NVENC, AMD AMF, Intel Quick Sync), found by testing them on your PC.
- Constant quality, a bitrate (two passes on the processor), or a file size ("at most 10 MB"); speed, resolution,
  frame rate, deinterlacing when the video is interlaced, denoising, sharpening, automatic black-bar removal, rotation
  and mirroring, black and white, and a range (each file cut from one time to another).
- Every audio track (copied when the container takes it, else AAC or Opus), subtitles (text converted for MP4),
  chapters and metadata kept. MP4, MKV, WebM and MOV.
- Presets: *Balanced* (H.265), *Compatible* (H.264), *Smallest* (AV1), *Fastest* (graphics card), *Fast 1080p*
  (HandBrake's default), *Web* (VP9), *Remux* (no re-encoding).

**Every batch**
- Uses every core: images and audio one file per thread; video several encodes at once, sized to the processor and
  the video. The window stays quick (workers run below normal priority); the PC does not sleep mid-batch.
- Never writes over an original (even through a mapped drive, `subst` or a junction). Outputs are written under a
  temporary name and renamed only when complete: a stop never leaves half a file, and a crash can leave only a
  `.cftmp` file, which the next run of the batch replaces.
- Keeps dropped folders' layout (or the full path, or one folder, or next to the originals); existing outputs are
  replaced, skipped (re-running a big batch resumes it) or kept beside new numbered names.
- Can keep the original wherever the result would be larger.
- Pause, stop, retry the failed files; outputs keep the originals' dates.

<p align="center">
  <img src="docs/images/images-done.png" width="860" alt="A finished batch of twelve photos converted to WebP, with each file's new size and the batch's speed">
</p>

Every setting, its default and the reason for it: [docs/OPTIONS.md](docs/OPTIONS.md).

## Speed

ConvertForm is built for big batches:
- Images and audio convert one file per thread, largest first, with enough workers that the last files do not run
  alone; each worker reuses its memory from file to file.
- JPEGs are decoded straight at the size needed (shrink-on-load), re-saved at the same size without leaving YUV, and
  turned into WebP from their YUV planes: work an RGB pipeline would spend on color conversions is skipped.
- Videos run several encodes at once, sized to the processor and the video, because one encode rarely keeps every
  core busy.

Measured against the programs it replaces, on the same PC (Ryzen 9 5950X) with the same inputs and settings, and
with the output quality checked as well ([every case, the method and the caveats](docs/BENCHMARKS.md)):

| Batch | The original | ConvertForm |
|---|---:|---:|
| 120 24-MP JPEGs to 1080p JPEG | Resizer3 3.00 s | **2.44 s** (1.23x) |
| 120 24-MP JPEGs to PNG at 50% | Resizer3 11.11 s | **5.46 s** (2.03x) |
| 24 HEIC photos to JPEG | Resizer3 cannot | **1.89 s** |
| 400 short WAVs to MP3 | AudioConverter 7.90 s | **2.80 s** (2.83x) |
| 40 songs to AAC | AudioConverter 14.24 s | **8.88 s** (1.60x) |
| 40 songs to FLAC | AudioConverter 1.92 s | **1.64 s** (1.17x) |
| 6 clips to H.265 10-bit (HandBrake's H.265 MKV 1080p30) | HandBrake 211.4 s | **160.9 s** (1.31x) |
| 6 clips to AV1 (HandBrake's AV1 MKV 2160p60 4K) | HandBrake 293.1 s | **238.0 s** (1.23x) |
| 6 clips to H.265 on the graphics card (HandBrake's H.265 VCN 1080p) | HandBrake 40.7 s | **14.4 s** (2.83x) |

The pictures and videos it writes score as well as the originals' or better (SSIM and PSNR against the source), and
its audio decodes to the same samples or the same SNR. Every case measured is faster than the original.

## Install

Download `ConvertForm-Setup.exe` from the [latest release](https://github.com/rockenrooster/ConvertForm/releases/latest)
and run it. It installs for your user only (no administrator rights) and can add ConvertForm to the *Send to* menu;
files sent while ConvertForm is open are added to the open window.
Or download `ConvertForm.exe` and run it from anywhere: it is the whole program.

> Windows may say "Windows protected your PC", because the installer is not signed with a paid certificate.
> Click **More info**, then **Run anyway**.

On first start ConvertForm takes over Resizer3's and AudioConverter's saved choices (output folders, formats,
quality) if they are on the PC.

## Updates

ConvertForm checks GitHub for a newer release when it starts (Settings can turn this off) and offers it in a bar under
the header: Install now updates in one click (ConvertForm closes, installs the update and opens again), and What's new
shows what changed since your version. An update is installed only when its manifest carries a valid signature from this project's key, compiled into
the app, and the downloaded installer's size and SHA-256 match it. The check sends nothing about you or your PC: one
request to `api.github.com` with the user agent `ConvertForm/<version>`.

## Command line

The same engine without the window, for scripts:

```powershell
ConvertForm.exe convert D:\Photos --out D:\Web --image-format webp --quality 85 --fit 3840x2160
ConvertForm.exe convert D:\Music --out D:\Phone --audio-format opus --bitrate 128
ConvertForm.exe convert D:\Videos --out D:\Small --preset smallest --jobs 2
ConvertForm.exe convert --help
```

## Building from source

Requirements: Windows 10 or 11 x64, Visual Studio 2022 or later with the C++ tools, Rust (the version in
`rust-toolchain.toml`), [vcpkg](https://github.com/microsoft/vcpkg) (`VCPKG_ROOT`), PowerShell 7, and
[Inno Setup 6](https://jrsoftware.org/isinfo.php) for the installer. Optional but faster: clang on `PATH` (LLVM or
llvm-mingw), which then compiles FFmpeg (see [docs/BENCHMARKS.md](docs/BENCHMARKS.md)).

```powershell
.\build.ps1 -Deps      # first time: builds FFmpeg and the codecs with vcpkg (about 30 minutes), then the app
.\build.ps1            # the app, its self-check, the installer
cargo test --workspace
```

The native libraries are pinned in `vcpkg.json` with overlay ports in `vcpkg/ports`; `THIRD-PARTY-NOTICES.md` lists
them with their licenses.

## License

ConvertForm is free software: GPL-3.0-or-later (`LICENSE`). It links x264 and x265 (GPL), FFmpeg built with
`--enable-gpl`, and the other libraries listed in `THIRD-PARTY-NOTICES.md`.

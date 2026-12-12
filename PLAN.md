# ConvertForm plan

ConvertForm is one Windows app that does the work of three: **Resizer3** (batch image conversion and resizing,
C#/.NET 10, libvips + TurboJPEG + MagicScaler), **AudioConverter** (batch audio conversion, C#/.NET 10, FFmpeg
through FFmpeg.AutoGen) and a **VidCoder-style video converter** (VidCoder is a HandBrake front end). It is written in
Rust, ships as one self-contained executable (and an installer that updates itself), and is built to keep every core
of the machine busy on large batches.

## What the owner asked for (2026-12-12)

- Fast, small, lightweight, beautiful Rust app with all of Resizer3's, AudioConverter's and a VidCoder-like video
  converter's functionality.
- Public repository.
- Self-contained; faster than each original in every category, above all on batches using the full CPU.
- An updater like WaveForm's (signed manifest on GitHub Releases, verified installer).
- Advanced options available, defaults intelligent and excellent.
- Done when all of this holds and the program is stable.

## Decisions taken (the owner said to proceed without stopping to ask)

1. **Shape**: a new app, not a port in place. Resizer3 and AudioConverter stay as they are; ConvertForm installs
   beside them with its own name, data folder (`%LOCALAPPDATA%\ConvertForm`), single-instance name and update channel
   (`github.com/rockenrooster/ConvertForm`, tags `v<x.y.z.w>`). On first start it imports the originals' settings.
2. **UI**: eframe/egui with the glow renderer, as WaveForm uses: a custom dark theme, one window with Images, Audio and
   Video tabs, virtualised lists that hold tens of thousands of files, and repaint only on input or progress (idle
   CPU stays at zero).
3. **Engines**, all linked statically into `ConvertForm.exe` (no runtime, no DLLs):
   - **Images**: libjpeg-turbo 3 (with DCT-domain shrink-on-load), libwebp, libheif + libde265 (HEIC),
     libavif + dav1d (AVIF), libjxl (JPEG XL), and pure Rust for PNG, GIF, BMP, TIFF and ICO.
     Resizing with `fast_image_resize` (AVX2, Lanczos3, as libvips' thumbnail uses).
   - **Audio**: FFmpeg 8 libraries in process (a small C layer does the libav* transcoding), one file per worker
     thread, so batches of thousands of small files pay no process start.
   - **Video**: FFmpeg 8's own `ffmpeg` program compiled into the same exe and run as worker processes
     (`ConvertForm.exe --ffmpeg ...`), as VidCoder runs HandBrake in worker processes: battle-tested stream handling,
     crash isolation, and several encodes at once. x264, x265 (8/10/12-bit), SVT-AV1, libvpx, NVENC, AMF and QSV.
   - Built with vcpkg (`vcpkg.json`, triplet `x64-windows-static-release`) with two overlay ports: FFmpeg with an
     SVT-AV1 feature, and x265 built as one 8/10/12-bit library.
4. **Licence**: GPL-3.0-or-later. Linking x264 and x265 statically makes the program a GPL work; FFmpeg is built with
   `--enable-gpl`. Third-party notices and the source offer are in `THIRD-PARTY-NOTICES.md`.
5. **Platform**: Windows 10 and 11, x64.
6. **Updates**: WaveForm's design, ported: the app reads release tags from GitHub, downloads
   `ConvertForm-Setup.exe.manifest.json` and its RSA signature, verifies it against the public key compiled in, then
   downloads the installer, checks its size and SHA-256 while streaming and again before running it silently. A new
   key pair is made once (`tools\new-signing-key.ps1`); the private key stays in `keys\` (git-ignored) and in the
   GitHub environment secret.

## How it is faster

| Where the originals lose time | What ConvertForm does instead |
|---|---|
| .NET runtime start, JIT, GC (all three) | Native code, no runtime: the window is up in well under 100 ms |
| Resizer3: libvips' general pipeline per file, NetVips interop, a GDI+ pass for EXIF dates | Purpose-built per-format paths: DCT-scaled JPEG decode, SIMD resize, direct encoder calls, metadata copied as bytes |
| Resizer3: BMP/GIF/ICO through MagicScaler + GDI+ | Direct encoders in Rust |
| AudioConverter: per-sample FIFO copies in C#, one bounded channel | libav* filter graph sized to the encoder's frame, zero-copy where the formats allow, stream copy when no re-encode is needed |
| VidCoder/HandBrake: one encode at a time by default, HandBrake's fixed filter chain | Several encodes at once, sized to the cores and the encoder's own scaling; GPU encoders offered when present |

Every claim above is measured before it goes in the README: `tools\bench\` holds the harnesses and corpora recipes,
`docs\BENCHMARKS.md` the method and the numbers.

## Targets (basis in brackets)

- Startup to first frame ≤ 150 ms; exe ≤ 60 MB with all codecs [egui/glow spike on WaveForm: ~120 ms; codec sizes].
- Idle CPU 0 ms/s with no batch running [egui reactive repaint].
- Image batch throughput ≥ Resizer3 on every input/output pair measured, with the same encoder settings
  [same codec libraries, less overhead per file].
- Audio batch throughput ≥ AudioConverter for every output format, and ≥ 2x on batches of small files
  [no .NET, no per-sample copies].
- Video batch time ≤ VidCoder's default (one encode at a time) for the same encoder and settings, and well under it
  on batches [several encodes at once].

## Compatibility that must not break

- Output files are never written over an input, even through mapped drives, `subst` or junctions (file-ID check).
- Outputs are written to a temporary name and renamed into place only when complete.
- Colliding output names get ` (2)`, ` (3)`; folder structure is kept as in Resizer3 (dropped folder name, or the full
  path without the drive root).
- Output files keep the input's modified time; JPEG/WebP/PNG keep EXIF, ICC and XMP; audio keeps tags and cover art.
- The update manifest format, asset names and signature scheme are WaveForm's (`updater.md`).

## Phases

1. Foundations: workspace, settings, output planning, updater, static native libraries. Gate: tests pass, the exe
   starts on a clean machine without the VC++ runtime.
2. Engines, headless (`ConvertForm.exe convert ...` CLI): images, audio, video. Gate: corpus conversions match the
   expected outputs; `--self-check` passes.
3. UI: the three tabs, presets, advanced options, progress and failures. Gate: startup and idle targets.
4. Benchmarks against the originals on the same machine and corpora. Gate: every category at or above the original.
5. Release: installer, signed manifest, GitHub Actions, public repository, first release; the updater tested against
   the real release.

## Risks

- FFmpeg + codecs static build on MSVC (vcpkg): long first build; CI needs a cache. Fallback: publish the built
  libraries as a pinned release asset that CI downloads.
- Text subtitle burn-in needs libass (vcpkg's port needs fontconfig); left out of the first release.
- HEIC/AVIF still images with grids and transforms: libheif and libavif handle them; covered by corpus tests.

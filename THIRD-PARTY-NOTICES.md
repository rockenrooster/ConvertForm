# Third-party software in ConvertForm

ConvertForm is free software under the GNU General Public License, version 3 or later (`LICENSE`). Its executable
links the following libraries statically. Because x264 and x265 are GPL-licensed and FFmpeg is built with
`--enable-gpl`, the program as a whole is distributed under the GPL.

| Library | Version | License | Source |
|---|---|---|---|
| FFmpeg (libavcodec, libavformat, libavfilter, libavutil, libswscale, libswresample, and the `ffmpeg` program) | 8.0.1 | GPL-2.0-or-later (built with `--enable-gpl`) | https://ffmpeg.org, tag `n8.0.1` |
| x264 | 0.164.3108 | GPL-2.0-or-later | https://code.videolan.org/videolan/x264 |
| x265 (8- and 10-bit) | 4.1 | GPL-2.0-or-later | https://bitbucket.org/multicoreware/x265_git, tag `4.1` |
| SVT-AV1 | 3.1.2 | BSD-3-Clause-Clear and the AOM patent license | https://gitlab.com/AOMediaCodec/SVT-AV1 |
| FAST corner detector (fastfeat, used by SVT-AV1) | 391d5e9 | BSD-3-Clause | https://github.com/edrosten/fast-C-src |
| dav1d | 1.5.2 | BSD-2-Clause | https://code.videolan.org/videolan/dav1d |
| libvpx | 1.15.2 | BSD-3-Clause | https://chromium.googlesource.com/webm/libvpx |
| Opus | 1.5.2 | BSD-3-Clause | https://opus-codec.org |
| LAME | 3.100 | LGPL-2.0-or-later | https://lame.sourceforge.io |
| libvorbis, libogg | 1.3.7, 1.3.6 | BSD-3-Clause | https://xiph.org |
| SoX Resampler (libsoxr) | 0.1.3 | LGPL-2.1-or-later | https://sourceforge.net/projects/soxr |
| AMD AMF headers | 1.5.0 | MIT | https://github.com/GPUOpen-LibrariesAndSDKs/AMF |
| NVIDIA codec headers (ffnvcodec) | 13.0.19.0 | MIT | https://git.videolan.org/?p=ffmpeg/nv-codec-headers.git |
| Intel Media SDK dispatcher (mfx-dispatch) | 1.35.1 | MIT | https://github.com/lu-zero/mfx_dispatch |
| zlib | 1.3.1 | Zlib | https://zlib.net |
| libjpeg-turbo | 3.1.3 | IJG, BSD-3-Clause, Zlib | https://libjpeg-turbo.org |
| libwebp | 1.6.0 | BSD-3-Clause | https://chromium.googlesource.com/webm/libwebp |
| libheif | 1.21.2 | LGPL-3.0-or-later | https://github.com/strukturag/libheif |
| libde265 | 1.0.16 | LGPL-3.0-or-later | https://github.com/strukturag/libde265 |
| libavif | 1.3.0 | BSD-2-Clause | https://github.com/AOMediaCodec/libavif |
| libyuv | 1916 | BSD-3-Clause | https://chromium.googlesource.com/libyuv/libyuv |
| libjxl | 0.11.1 | BSD-3-Clause | https://github.com/libjxl/libjxl |
| Brotli, Highway, Little CMS | 1.2.0, 1.3.0, 2.18 | MIT, Apache-2.0, MIT | https://github.com/google/brotli, https://github.com/google/highway, https://littlecms.com |
| Rust crates (egui, eframe, fast_image_resize, png, gif, tiff, image, rayon, serde, windows-sys and their dependencies) | see `Cargo.lock` | MIT and/or Apache-2.0 | https://crates.io |

## Building it yourself

Everything above is built from source by vcpkg from the versions pinned in this repository (`vcpkg.json` and the
overlay ports in `vcpkg/ports`): FFmpeg gains an SVT-AV1 option and exports its `ffmpeg` program's sources, x265 is
built as one 8/10-bit library, and dav1d gets a one-line fix for Visual Studio 2026. `build.ps1 -Deps` runs the whole
build.

## Written offer

For three years from each release, the complete corresponding source code of that release (ConvertForm's own source
at the release's tag, and the exact sources of every library above with the build recipes in `vcpkg/ports`) is
available from https://github.com/rockenrooster/ConvertForm. If it is ever unavailable there, open an issue in that
repository and a copy will be provided at no charge beyond the cost of the medium.

# Changelog

Notes for each version, newest first. The app shows the notes of the versions after yours when it offers an update.

## Unreleased

## 0.1.0.11

- Stop answers at once: the button turns into an amber "Stopping…", with how many files are still to end, and the list
  marks the files being stopped and those that were not started. It looked as if nothing had happened before.
- Stopping is quicker: WebP and JPEG XL pictures end in the middle of their encoding, other pictures at their next step,
  instead of being converted to the end first (eight 24-megapixel photos to JPEG XL: under half a second, not 7 to 13).

## 0.1.0.10

- Security: opening a HEIC photo loaded every DLL in the root of the current drive, in all versions so far. A USB stick
  or a disk image could have run code that way. ConvertForm looks for DLLs neither there nor in the current folder now,
  and the portable version takes Windows' own only from Windows, not from the folder it lies in.
- A setting changed right after another one is saved at once, not only when the window is next used.

## 0.1.0.9

- HEIC photos convert about twice as fast (batches of 48: 2.3 times to JPEG, 1.6 times to WebP).
- Videos with text subtitles convert to MP4 and MOV. ConvertForm's FFmpeg lacked the subtitle encoder they need, and
  every such file failed.
- More videos that failed and now convert: films with 5.1 sound (AC-3, DTS) to Opus, and so to WebM; VP9 picked in the
  Codec list; FLAC or Opus sound into MOV (it becomes AAC); and H.265 on an AMD card for videos under 384 pixels across
  (the CPU encodes small ones now).
- New: a file size instead of a quality for video ("at most 10 MB"). Sound and picture share it, and the picture is made
  smaller when the size needs it.
- New: animated GIFs stay animated when they become WebP.
- New: "Keep the original if the result is larger", for every kind of file. A video that grows past its original is
  stopped early.
- New: the taskbar button flashes when a batch ends while you are in another window.
- HEICs written by Windows itself have the right colors (reds and greens were off).
- Large pictures open that were refused: TIFFs over 256 MB of pixels (16-bit photos from 45 megapixels, big scans), BMPs
  over 512 MB, GIFs over 12 megapixels.
- Scanned TIFFs open: faxes and other 1-bit scans, palettes, JPEG in TIFF, a plane for each color.
- GIFs of drawings and screenshots with up to 256 colors keep them exactly. TIFF files keep XMP. MKV to MKV keeps the
  fonts of styled subtitles.
- The WebP effort slider says what it trades: 2 is nearly 3 times as fast as 4, for files 4% larger.
- Picking WebM or MOV also picks a codec it can hold, and choosing a video preset keeps your range, rotation and ffmpeg
  options.
- "No audio" on a file that has only sound says so instead of keeping the sound, and "Name ends" says when it has a
  character that a file name cannot contain.
- The "._" files a Mac leaves on USB drives are not picked up. Nothing is left in the output folder by a two-pass encode
  that fails, or by a crash in a converter. A retry that cannot start leaves the list as it was.
- The tabs show when the pointer is over them, and the totals show growth as +20% (it was +-20%).

## 0.1.0.8

- A damaged or giant picture (over 1,000 megapixels, or an output that large) is refused with a message instead of
  closing ConvertForm.
- A JPEG with a damaged header no longer makes the JPEGs after it fail too ("two SOI markers").
- "Remove location (GPS)" also takes the location out of XMP (written by Lightroom, Photoshop and drones), not only
  out of EXIF.
- WebM: audio WebM cannot hold is encoded as Opus (it was AAC, which failed), and copying H.264 or H.265 video into
  WebM says what to choose instead of failing with FFmpeg's error.
- Clear while folders are still being read no longer brings their files back.
- Resizing by a percentage gives the exact size (70 % of 1000 pixels gave 699).
- GIF: big bright pictures (about 7 megapixels and up) get the palette they should.
- Animated JPEG XL: the first frame is converted, not the last, and the others no longer take memory.
- One unreadable value in settings.json (a hand edit) now resets only that setting; the file is kept as
  settings.bad.json.
- "Check for updates now" waits while an update downloads.

## 0.1.0.7

- Updates install with one click: a bar under the header offers Install now (ConvertForm closes, updates itself and
  opens again), Later, and What's new, which shows what changed since your version in its own window.
- Settings shows the version and what the last update check found, and can still install an update after Later.

## 0.1.0.6

- A new icon: Resizer3's pinwheel of four blocks, tilted, in ConvertForm's colours.
- Settings, cleaner: each group in its own card, controls lined up at one width, two- and three-way choices as
  segmented buttons, and "Advanced" as a full-width bar. The Settings window is grouped the same way and closes with
  Esc.
- "Open folder" sits with the Convert button instead of a small link at the bottom left.
- Video: the encoder reads "CPU" instead of "Processor".

## 0.1.0.5

- Video: graphics-card encodes always decode on the processor. "Decode on the graphics card" (off by default) now
  applies to processor encoders only: on the card together, two encodes at once made the AMD driver time out.

## 0.1.0.4

- Video, graphics-card encoders: about 3 times faster, smaller files and sharper pictures. Decoding on the graphics
  card is now off by default (the pictures came back to the processor for the filters: 2.8 times slower, and it cost
  quality), and predicted pictures use HandBrake's quality steps. Against HandBrake's AMD VCN presets: H.265 2.8x,
  AV1 2.9x as fast. "Decode on the graphics card" stays in Advanced for slow processors.
- Video, AV1 on the processor: more encodes at once (SVT-AV1 uses fewer threads per encode), and every batch is split
  into full rounds (6 files run 3 and 3, not 4 and 2): 10 to 15% faster here.
- Video list: the Status column (progress bars) is always in view; at the default window size the video facts pushed
  it past the edge.

## 0.1.0.3

- Long hints wrap in the settings column, which no longer widens to its maximum and loses its margin (its width
  starts at the default once after this update).
- Video: batches of phone videos filmed upright run as many encodes at once as landscape ones (about 12% faster
  here).

## 0.1.0.2

- Faster audio, and faster video decoding: FFmpeg is now compiled with clang, which runs its hand-written assembly
  and optimizes it better. Against AudioConverter: AAC 1.6x, Opus 1.55x, Vorbis 1.3x, MP3 1.2x and FLAC 1.17x as
  fast (FLAC was slower before).
- Video, Advanced: rotate, mirror, sharpen, black and white, and a range that cuts each file from one time to another.
  Command line: --rotate, --flip, --sharpen, --grayscale, --start and --end.
- Video: phone videos filmed upright are no longer squashed when the resolution is limited.
- Command line: output piped into a program that stops reading early no longer ends the batch half-way.

## 0.1.0.1

- The update window shows what is new in the update (it said the notes could not be read).
- Video: "Fast 1080p" is H.264 level 4.0 with that level's bitrate cap, as in HandBrake, so players rated for the
  level play the files. AV1 uses SVT-AV1's own tuning, as HandBrake does: smaller files at the same quality setting.
- Video, Advanced: the encoder's own options can be added (x264, x265, SVT-AV1).
- Command line: --ten-bit and --eight-bit, --video-audio, --video-audio-bitrate and --encoder-params.

## 0.1.0.0

- First release: images, audio and video converted in batches by one small program with no runtime to install.
- Images: JPEG, PNG, WebP, HEIC/HEIF, AVIF, JPEG XL, TIFF, GIF, BMP, ICO, TGA, QOI and PNM in; JPEG, WebP, JPEG XL,
  PNG, TIFF, BMP, GIF and multi-size ICO out. Resize by percentage, to fit a box, by the longest side, width or
  height; EXIF orientation applied; EXIF, XMP, IPTC and color profiles kept (location removable); JPEGs re-packed as
  JPEG XL without loss.
- Audio: anything FFmpeg reads (and the sound of videos) to MP3, AAC, Opus, Vorbis, FLAC, ALAC, WAV, AIFF or WMA, with
  tags and cover art; files already in the target format are copied instead of re-encoded; loudness evened out
  (EBU R128) on request.
- Video: H.264, H.265 (10-bit), AV1 (SVT-AV1) and VP9 on the processor, or NVIDIA, AMD and Intel graphics-card
  encoders; presets from "Balanced" to "Remux"; resolution, frame rate, deinterlacing, denoising, auto-crop; every
  audio track and subtitle kept; several encodes at once, sized to the processor.
- Batches use every core; outputs never replace an input, are written under a temporary name and renamed when
  complete, and keep the originals' dates. Pause, stop, retry the failed files.
- Resizer3's and AudioConverter's saved settings are imported on the first start.
- Files sent to ConvertForm while it is open (Send to, opening files with it) are added to the open window.
- FLAC files are made at level 5, the standard every player handles; another level can be chosen in Settings, after a
  warning that levels above 5 do not play on some car stereos.
- Updates: signed releases on GitHub, checked at start (Settings can turn it off), installed with one click.


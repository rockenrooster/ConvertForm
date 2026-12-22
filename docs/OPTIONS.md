# Options and their defaults

Every setting ConvertForm has, what it starts at, and why. The main choices sit at the top of each tab; the rest are
under **Advanced**, and the batch-wide ones in **Settings** (the gear). The command line takes the same settings
(`ConvertForm.exe convert --help`).

## Every batch

| Setting | Default | Why |
|---|---|---|
| Worker threads | Auto | Images and audio: one file per thread, as many workers as a simulation of the batch (file sizes, cores, memory) finds fastest, so the last files do not run alone. Video: encodes at once from the output's size and the encoder (SVT-AV1 uses fewer threads per encode than x264 and x265), split into full rounds. |
| Priority | Below normal | The PC stays responsive during a long batch; the batch still gets every idle cycle. |
| Keep the originals' dates | On | Outputs sort by when the photo or song was made, not when it was converted. |
| Keep the PC awake | On | A batch left overnight finishes. |
| Check for updates | On | One request to GitHub at start; updates are signed and verified before they run. |
| Save to | `Pictures`, `Music` or `Videos` `\ConvertForm` | Never next to the originals unless asked, so a folder of originals is never mixed with outputs. |
| Folders | Keep dropped folders | A dropped folder's layout comes along (Resizer3's behaviour); also the full path, one folder, or beside the originals. |
| If it exists | Images: replace; audio and video: keep both | Re-running a picture batch refreshes it; audio and video outputs are slower to remake, so nothing is lost by accident. Skip resumes a stopped batch. |
| Name ends | Nothing added | Optional suffix (`-web`, `_small`). |
| Keep the original if the result is larger | Off | For shrinking a folder: the output folder then has the smaller of the two for every file, and a video that has grown past its original is stopped early. Only where the output is the same content: not where you cut, resize, turn, or take metadata or tracks out. |

Always on, not settings: an output never replaces an input (checked by file identity, through mapped drives, `subst`
and junctions); outputs are written under a temporary name and renamed when complete.

## Images

| Setting | Default | Why |
|---|---|---|
| Format | WebP | About 30% smaller than JPEG at the same look, with transparency; every current browser and OS reads it. JPEG, JPEG XL, PNG, TIFF, BMP, GIF and ICO too. |
| Quality | 85 | Indistinguishable from the original for photos at normal viewing; the usual web setting. |
| Effort (WebP) | 4 | libwebp's default. Measured on photos at quality 85: 2 is 2.8 times as fast for files 4% larger (and 0.4 dB), 6 is 3% smaller and a quarter slower; 3 and 5 gain nothing over 4. |
| Size | Keep | Resizing is a choice: by percent, to fit 4K / 1440p / 1080p / 720p or a custom box, by the longest side, width or height. |
| Enlarge small pictures | Off | Upscaling adds size, not detail. |
| Resampling (Advanced) | Lanczos3 | Sharp and clean for photos, as libvips' thumbnail uses; Catmull-Rom, Mitchell (soft), area average (line art), bilinear and nearest (pixel art) are there. JPEGs shrink in the decoder first when the target is half the size or less. |
| JPEG chroma (Advanced) | Auto: 4:4:4 at quality 90 and up, 4:2:0 below | Full color detail when quality is the point, smaller files otherwise. |
| JPEG progressive / optimized (Advanced) | Off | Baseline JPEGs encode fastest and open everywhere. |
| WebP lossless / sharp color edges (Advanced) | Off | Lossless is for graphics; sharp YUV costs time for small gains on photos. |
| PNG level (Advanced) | 6 | zlib's sweet spot; 9 is much slower for a few percent. |
| JPEG XL effort (Advanced) | 6, JPEGs repacked losslessly | A JPEG becomes a JPEG XL about 20% smaller that rebuilds the original bit for bit. |
| TIFF compression (Advanced) | None | As libvips writes TIFF, for editors that expect plain TIFF; LZW and Deflate are there. |
| ICO (Advanced) | Every size: 16, 24, 32, 48, 64, 128 and 256 px | One icon file that looks right everywhere Windows shows it (or 256 px only). |
| Metadata (Advanced) | Keep all (EXIF, XMP, IPTC, color profile) | A converted photo keeps its camera, date and colors; or the color profile only, or remove all. (TIFF takes XMP and the color profile; BMP, GIF and ICO have no place for any.) |
| Remove location (Advanced) | Off | Opt-in, for photos about to be shared. |
| Always on | | Pictures turned by EXIF are measured and saved upright; transparency is flattened onto white only for formats without it; an opaque alpha channel is dropped; an animated GIF stays animated in WebP (the other formats take its first frame, with a note). |

Quick choices set several of these at once: Web (WebP, fit 4K), Share (JPEG, 2048 px), Lossless (PNG), Archive
(JPEG XL), Icons (ICO).

## Audio

| Setting | Default | Why |
|---|---|---|
| Format | MP3, VBR V0 | Plays on everything; V0 is transparent for nearly everyone at about two thirds of 320 kbps. AAC, Opus, Ogg Vorbis, FLAC, ALAC, WAV, AIFF and WMA too. |
| Bitrate (constant-rate formats) | 256 kbps (Opus less) | Transparent for AAC; Opus is transparent lower. |
| Vorbis quality | 6 | About 192 kbps, transparent. |
| FLAC level | 5 | What every player and car stereo decodes; other levels after a warning (some car stereos fail above 5). |
| Sample rate, channels, bit depth | Same as the source | Nothing is resampled or mixed down unless asked. |
| Loudness | Off | Evening out loudness (EBU R128 at -14, -16 or -23 LUFS, true peak under -1 dBTP) changes the music; opt-in. |
| Keep tags, keep cover art (Advanced) | On | A converted library stays a library. |
| Copy files already in this format (Advanced) | On | A file already in the target format (and not above the bitrate asked for) is copied, not re-encoded: no generation loss, no time. |
| High-quality resampling (Advanced) | On (SoX) | Clean sample-rate changes when one is asked for. |

Quick choices: MP3 V0, MP3 320, AAC 256, Opus 160, FLAC, Podcast.

## Video

The preset is the starting point; every setting below it can then be changed.

| Preset | What it is |
|---|---|
| Balanced (default) | H.265 10-bit, constant quality 24, medium: about half the size of H.264 at the same quality; 10-bit keeps HDR. |
| Compatible | H.264, quality 21: plays and edits everywhere. |
| Smallest | AV1 (SVT-AV1) 10-bit: the smallest files at the same quality. |
| Fastest | The graphics card's H.265 encoder (NVIDIA, AMD or Intel, found by testing them): many times faster. |
| Fast 1080p | HandBrake and VidCoder's default: H.264 RF 22, at most 1080p30, level 4.0, first audio track as AAC stereo. |
| Web | VP9 and Opus in WebM. |
| Remux | No re-encoding: the container changes, every stream is kept. |

| Setting | Default (Balanced) | Why |
|---|---|---|
| Codec, encoder | H.265 on the CPU | Best quality per size; graphics-card encoders are listed when this PC has them (videos under 384 pixels across, which some of them refuse, are encoded on the CPU). |
| Rate | Quality 24 | Every file gets the bits it needs. Bitrate (with two passes on the CPU) is for devices with a limit; File size for messages and uploads (10 MB, say): the sound gets at most a fifth, the picture the rest, and it is made smaller when that is too little for its size. An encode that misses its size is made again, lower. |
| Speed | Balanced (medium) | x265's own default; seven steps from fastest to slowest. |
| 10-bit | On (H.265 and AV1) | No banding in gradients, and HDR stays HDR. |
| Resolution, frame rate | Same as the source | Limits (4K to 480p, 60 to 24 fps) are a choice; nothing is enlarged. |
| Container | MP4 | Plays everywhere. MKV holds anything; WebM is AV1 or VP9 with Opus sound; MOV takes H.264 and H.265, and no Opus or FLAC sound. |
| Audio tracks | All, copied when the container takes them | No generation loss; otherwise AAC (Opus in WebM) at 192 kbps per stereo pair, more for surround. |
| Subtitles | Keep | Text subtitles become the container's text format (MKV keeps styled ones with their fonts); picture subtitles need MKV (a note says when they are left out). |
| Deinterlace (Advanced) | When the file says it is interlaced | Progressive video is never touched (HandBrake's comb detection deinterlaced 596 of 600 frames of grainy progressive video). |
| Denoise, sharpen (Advanced) | Off | They change the picture; light, medium and strong are there. |
| Black bars (Advanced) | Keep | Auto-crop samples the video at several points and removes only bars present in every sample. |
| Rotate, mirror, black and white (Advanced) | Off | Phone videos are already turned upright from their rotation flag. |
| Range (Advanced) | The whole file | Each file can be cut from one time to another. |
| Decode on the graphics card (Advanced) | Off | Pictures decoded on the card come back to the CPU for the filters: CPU encodes were no faster. For slow CPUs, with CPU encoders only: graphics-card encodes always decode on the CPU (both on the card ran 2.8 times slower, and two at once timed the AMD driver out). |
| Keep chapters, keep metadata (Advanced) | On | |
| At once (Advanced) | Auto | From the cores, the output size and the encoder, in full rounds; graphics cards run two. |
| Encoder options, ffmpeg options (Advanced) | Empty | x264/x265/SVT-AV1 `key=value` parameters, or any ffmpeg output option, for what the window does not offer. |

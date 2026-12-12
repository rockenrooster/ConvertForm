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

## The PC

AMD Ryzen 9 5950X (16 cores, 32 threads), 64 GB of memory, Windows 11.

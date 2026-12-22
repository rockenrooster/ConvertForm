/* ConvertForm's native layer: the C side of the codecs whose APIs are built from large structs (libwebp, libheif,
 * libavif, libjxl, FFmpeg). Rust calls only these functions, with plain types, so no struct layout is shared across
 * the language boundary. Every buffer handed out is freed with cf_free. */
#ifndef CF_NATIVE_H
#define CF_NATIVE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* An 8-bit image: channels 1 (gray), 3 (RGB) or 4 (RGBA, straight alpha), rows packed (stride = width * channels).
 * Metadata is copied out as bytes: icc (an ICC profile), exif (TIFF structure, without the "Exif\0\0" header), xmp.
 * orientation is the EXIF orientation (1-8) still to apply to the pixels; 1 when the decoder applied it. */
typedef struct CfImage {
    uint32_t width;
    uint32_t height;
    uint32_t channels;
    uint32_t orientation;
    uint8_t *pixels;
    size_t pixels_size;
    uint8_t *icc;
    size_t icc_size;
    uint8_t *exif;
    size_t exif_size;
    uint8_t *xmp;
    size_t xmp_size;
} CfImage;

/* Metadata to write into an encoded file (any may be NULL). */
typedef struct CfMeta {
    const uint8_t *icc;
    size_t icc_size;
    const uint8_t *exif;
    size_t exif_size;
    const uint8_t *xmp;
    size_t xmp_size;
} CfMeta;

void cf_free(void *p);
void cf_image_free(CfImage *image);

/* Return values: 0 success, negative failure (err holds a message). */

/* WebP */
int cf_webp_info(const uint8_t *data, size_t size, uint32_t *width, uint32_t *height, int *has_alpha, int *animated);
int cf_webp_decode(const uint8_t *data, size_t size, CfImage *out, char *err, size_t errlen);
typedef struct CfWebpOptions {
    float quality;       /* 0-100 */
    int method;          /* 0-6 (effort) */
    int lossless;        /* 0/1 */
    int near_lossless;   /* 0-100, 100 = off */
    int exact;           /* keep RGB under transparent pixels */
    int threads;         /* 0/1: let libwebp use a second thread */
    int sharp_yuv;       /* better (slower) RGB->YUV */
    int alpha_quality;   /* 0-100 */
} CfWebpOptions;
int cf_webp_encode(const uint8_t *pixels, uint32_t width, uint32_t height, uint32_t channels, const CfWebpOptions *options,
                   const CfMeta *meta, uint8_t **out, size_t *out_size, char *err, size_t errlen);

/* WebP from YUV 4:2:0 planes already in WebP's range (BT.601, Y 16-235): no RGB in between. Lossy only. */
int cf_webp_encode_yuv420(const uint8_t *y, const uint8_t *u, const uint8_t *v, uint32_t width, uint32_t height, uint32_t y_stride,
                          uint32_t uv_stride, const CfWebpOptions *options, const CfMeta *meta, uint8_t **out, size_t *out_size, char *err,
                          size_t errlen);

/* Animated WebP from whole RGBA frames: new, add each with its start time, finish with the end time, free. */
typedef struct CfWebpAnim CfWebpAnim;
CfWebpAnim *cf_webp_anim_new(uint32_t width, uint32_t height, int loops, const CfWebpOptions *options); /* loops: 0 = forever */
int cf_webp_anim_add(CfWebpAnim *anim, const uint8_t *rgba, int start_ms);
int cf_webp_anim_finish(CfWebpAnim *anim, int end_ms, uint8_t **out, size_t *out_size, char *err, size_t errlen);
void cf_webp_anim_free(CfWebpAnim *anim);

/* HEIF / HEIC (libheif with FFmpeg's HEVC decoder, then libde265). Orientation (irot/imir) is applied by the decoder. */
int cf_heif_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen);
/* With one HEVC decoder: "ffmpeg" or "libde265" (NULL for the preferred one). */
int cf_heif_decode_by(const char *decoder, const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen);
/* The picture's own YCbCr planes when they are what JPEG stores; 1 when they are not. */
int cf_heif_decode_planes(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen);
/* Makes FFmpeg's HEVC decoder libheif's first choice (cf_hevc.c). */
int cf_hevc_register(void);
/* Whether the HEVC picture this thread decoded last was coded in full range. */
int cf_hevc_full_range(void);
int cf_heif_info(const uint8_t *data, size_t size, uint32_t *width, uint32_t *height);

/* AVIF (libavif + dav1d). orientation carries irot/imir for the caller to apply. */
int cf_avif_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen);

/* JPEG XL (libjxl). Orientation is applied by the decoder. */
int cf_jxl_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen);
typedef struct CfJxlOptions {
    float distance;   /* 0 = lossless; 1.0 ~ visually lossless */
    int effort;       /* 1-10 */
    int threads;
} CfJxlOptions;
int cf_jxl_encode(const uint8_t *pixels, uint32_t width, uint32_t height, uint32_t channels, const CfJxlOptions *options, const CfMeta *meta,
                  uint8_t **out, size_t *out_size, char *err, size_t errlen);
/* Re-packs a JPEG as a JPEG XL losslessly (the original JPEG can be rebuilt bit for bit). */
int cf_jxl_from_jpeg(const uint8_t *jpeg, size_t size, int effort, int threads, uint8_t **out, size_t *out_size, char *err, size_t errlen);

/* FFmpeg: media facts as JSON (UTF-8 path). */
int cf_av_probe_json(const char *path, char **json, char *err, size_t errlen);

/* A TIFF's first picture by FFmpeg's reader, which knows faxes, 1-bit scans, palettes and planes apart. The pixels alone:
 * no orientation or metadata. JPEG inside TIFF would come out black: that is for the caller to keep away. */
int cf_tiff_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen);

/* FFmpeg: one audio file to another. */
typedef struct CfAudioJob {
    const char *input;          /* UTF-8 */
    const char *output;         /* UTF-8; the extension decides nothing, muxer does */
    const char *muxer;          /* "mp3", "ipod", "flac", "ogg", "opus", "wav", "aiff", "w64", "matroska" ... */
    const char *encoder;        /* "libmp3lame", "aac", "libopus", "libvorbis", "flac", "alac", "pcm_s16le" ...; "copy" remuxes */
    int64_t bit_rate;           /* bits per second; 0 = encoder default or VBR */
    int vbr_quality;            /* -1 none; else global_quality in the codec's own scale (lame 0-9, vorbis -1..10) */
    int compression_level;      /* -1 none (flac 0-12) */
    int sample_rate;            /* 0 = keep (the nearest the encoder supports) */
    int channels;               /* 0 = keep; 1 mono; 2 stereo; 6 = 5.1 */
    int bits;                   /* 0 = keep/auto; 16, 24, 32 (float for pcm_f32) */
    double gain_db;             /* applied with the volume filter; 0 = none */
    int copy_metadata;
    int copy_cover;
    int resampler_soxr;         /* 1 = high-quality soxr resampling */
    int threads;                /* decoder threads */
    const char *encoder_options;/* "key=value:key=value" for the encoder, may be NULL */
    const char *muxer_options;  /* same, for the muxer */
} CfAudioJob;

/* progress(ctx, fraction 0..1) returns nonzero to cancel. Return: 0 done, 1 canceled, negative error.
 * warnings (may be NULL) receives a count of damaged packets that were skipped. */
typedef int (*CfProgressFn)(void *ctx, double fraction);
int cf_audio_transcode(const CfAudioJob *job, CfProgressFn progress, void *ctx, int *warnings, char *err, size_t errlen);

/* FFmpeg: integrated loudness (LUFS) and true peak (dBTP) of the first audio stream (EBU R128). */
int cf_audio_measure(const char *input, int threads, CfProgressFn progress, void *ctx, double *lufs, double *true_peak, char *err, size_t errlen);

/* Silences FFmpeg's log for in-process work (not for the worker program). */
void cf_av_quiet(void);

/* Encoders and muxers this build has (for capability checks). */
int cf_av_has_encoder(const char *name);
int cf_av_has_muxer(const char *name);
const char *cf_av_version(void);

/* The ffmpeg program itself (fftools), run in a worker process. Returns its exit code. */
int cf_ffmpeg_main(int argc, char **argv);

#ifdef __cplusplus
}
#endif
#endif

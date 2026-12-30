/* Image codecs with struct-heavy C APIs: libwebp, libheif, libavif, libjxl. See cf_native.h. */
#include "cf_native.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <webp/decode.h>
#include <webp/demux.h>
#include <webp/encode.h>
#include <webp/mux.h>

#include <libheif/heif.h>

#include <avif/avif.h>

#include <jxl/decode.h>
#include <jxl/encode.h>
#include <jxl/thread_parallel_runner.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

/* Pixel buffers come from Rust's allocator, so Rust takes them over without a copy (lib.rs). */
extern uint8_t *cf_rust_alloc(size_t size);
extern void cf_rust_free(uint8_t *p, size_t size);

/* Whether the batch this thread works for was stopped (stop.rs). The flag is read once, on the converting thread. */
extern const void *cf_stop_flag(void);
extern int cf_stop_requested(const void *flag);

/* Pictures over this many pixels are refused before any pixels are allocated (MAX_PIXELS in cf-core's image module). */
#define CF_MAX_PIXELS 1000000000ull

static void set_err(char *err, size_t errlen, const char *fmt, const char *detail) {
    if (err && errlen) {
        snprintf(err, errlen, fmt, detail ? detail : "");
    }
}

void cf_free(void *p) { free(p); }

void cf_image_free(CfImage *image) {
    if (!image) return;
    if (image->pixels) cf_rust_free(image->pixels, image->pixels_size);
    free(image->icc);
    free(image->exif);
    free(image->xmp);
    memset(image, 0, sizeof(*image));
}

static uint8_t *copy_bytes(const uint8_t *src, size_t size) {
    if (!src || !size) return NULL;
    uint8_t *p = (uint8_t *)malloc(size);
    if (p) memcpy(p, src, size);
    return p;
}

/* EXIF payloads in HEIF/AVIF/JXL start with a 4-byte offset to the TIFF header; some writers add "Exif\0\0". This
 * finds the TIFF header ("II*\0" or "MM\0*") so the caller always gets plain TIFF-structured EXIF. */
static void set_exif(CfImage *out, const uint8_t *data, size_t size) {
    if (!data || size < 8) return;
    size_t start = SIZE_MAX;
    for (size_t i = 0; i + 4 <= size && i < 16; i++) {
        if ((data[i] == 'I' && data[i + 1] == 'I' && data[i + 2] == 0x2A && data[i + 3] == 0) ||
            (data[i] == 'M' && data[i + 1] == 'M' && data[i + 2] == 0 && data[i + 3] == 0x2A)) {
            start = i;
            break;
        }
    }
    if (start == SIZE_MAX) return;
    out->exif = copy_bytes(data + start, size - start);
    out->exif_size = out->exif ? size - start : 0;
}

/* ------------------------------------------------------------------------------------------------------- WebP */

int cf_webp_info(const uint8_t *data, size_t size, uint32_t *width, uint32_t *height, int *has_alpha, int *animated) {
    WebPBitstreamFeatures features;
    if (WebPGetFeatures(data, size, &features) != VP8_STATUS_OK) return -1;
    *width = (uint32_t)features.width;
    *height = (uint32_t)features.height;
    *has_alpha = features.has_alpha;
    *animated = features.has_animation;
    return 0;
}

static void webp_metadata(const uint8_t *data, size_t size, CfImage *out) {
    WebPData wd = {data, size};
    WebPDemuxer *demux = WebPDemux(&wd);
    if (!demux) return;
    uint32_t flags = WebPDemuxGetI(demux, WEBP_FF_FORMAT_FLAGS);
    WebPChunkIterator it;
    if ((flags & ICCP_FLAG) && WebPDemuxGetChunk(demux, "ICCP", 1, &it)) {
        out->icc = copy_bytes(it.chunk.bytes, it.chunk.size);
        out->icc_size = out->icc ? it.chunk.size : 0;
        WebPDemuxReleaseChunkIterator(&it);
    }
    if ((flags & EXIF_FLAG) && WebPDemuxGetChunk(demux, "EXIF", 1, &it)) {
        /* Some writers keep the "Exif\0\0" header in the chunk; set_exif finds the TIFF header either way. */
        set_exif(out, it.chunk.bytes, it.chunk.size);
        WebPDemuxReleaseChunkIterator(&it);
    }
    if ((flags & XMP_FLAG) && WebPDemuxGetChunk(demux, "XMP ", 1, &it)) {
        out->xmp = copy_bytes(it.chunk.bytes, it.chunk.size);
        out->xmp_size = out->xmp ? it.chunk.size : 0;
        WebPDemuxReleaseChunkIterator(&it);
    }
    WebPDemuxDelete(demux);
}

int cf_webp_decode(const uint8_t *data, size_t size, CfImage *out, char *err, size_t errlen) {
    memset(out, 0, sizeof(*out));
    WebPBitstreamFeatures features;
    VP8StatusCode status = WebPGetFeatures(data, size, &features);
    if (status != VP8_STATUS_OK) {
        set_err(err, errlen, "Not a readable WebP file (status %s).", status == VP8_STATUS_NOT_ENOUGH_DATA ? "truncated" : "invalid");
        return -1;
    }
    out->width = (uint32_t)features.width;
    out->height = (uint32_t)features.height;
    out->orientation = 1;

    if (features.has_animation) {
        /* The first frame of an animation, composed on its canvas. */
        WebPAnimDecoderOptions options;
        if (!WebPAnimDecoderOptionsInit(&options)) return -1;
        options.color_mode = MODE_RGBA;
        options.use_threads = 0;
        WebPData wd = {data, size};
        WebPAnimDecoder *decoder = WebPAnimDecoderNew(&wd, &options);
        if (!decoder) {
            set_err(err, errlen, "The animated WebP could not be read.%s", NULL);
            return -1;
        }
        WebPAnimInfo info;
        uint8_t *frame = NULL;
        int timestamp = 0;
        if (!WebPAnimDecoderGetInfo(decoder, &info) || !WebPAnimDecoderGetNext(decoder, &frame, &timestamp) || !frame) {
            WebPAnimDecoderDelete(decoder);
            set_err(err, errlen, "The animated WebP has no readable frame.%s", NULL);
            return -1;
        }
        out->width = info.canvas_width;
        out->height = info.canvas_height;
        out->channels = 4;
        out->pixels_size = (size_t)out->width * out->height * 4;
        out->pixels = cf_rust_alloc(out->pixels_size);
        if (out->pixels) memcpy(out->pixels, frame, out->pixels_size);
        WebPAnimDecoderDelete(decoder);
        if (!out->pixels) return -1;
        webp_metadata(data, size, out);
        return 0;
    }

    out->channels = features.has_alpha ? 4 : 3;
    out->pixels_size = (size_t)out->width * out->height * out->channels;
    out->pixels = cf_rust_alloc(out->pixels_size);
    if (!out->pixels) {
        set_err(err, errlen, "Out of memory.%s", NULL);
        return -1;
    }
    WebPDecoderConfig config;
    if (!WebPInitDecoderConfig(&config)) {
        cf_image_free(out);
        return -1;
    }
    config.output.colorspace = features.has_alpha ? MODE_RGBA : MODE_RGB;
    config.output.is_external_memory = 1;
    config.output.u.RGBA.rgba = out->pixels;
    config.output.u.RGBA.stride = (int)(out->width * out->channels);
    config.output.u.RGBA.size = out->pixels_size;
    status = WebPDecode(data, size, &config);
    WebPFreeDecBuffer(&config.output);
    if (status != VP8_STATUS_OK) {
        cf_image_free(out);
        set_err(err, errlen, "The WebP file is damaged or truncated.%s", NULL);
        return -1;
    }
    webp_metadata(data, size, out);
    return 0;
}

static int webp_writer(const uint8_t *data, size_t size, const WebPPicture *picture) {
    return WebPMemoryWrite(data, size, picture);
}

static const char *webp_error_text(WebPEncodingError error) {
    switch (error) {
    case VP8_ENC_ERROR_OUT_OF_MEMORY: return "out of memory";
    case VP8_ENC_ERROR_BITSTREAM_OUT_OF_MEMORY: return "out of memory for the output";
    case VP8_ENC_ERROR_BAD_DIMENSION: return "the picture is too large for WebP (16383 x 16383 at most)";
    case VP8_ENC_ERROR_PARTITION0_OVERFLOW:
    case VP8_ENC_ERROR_PARTITION_OVERFLOW: return "the picture is too detailed for this quality";
    case VP8_ENC_ERROR_FILE_TOO_BIG: return "the output would be larger than 4 GB";
    default: return "the encoder failed";
    }
}

/* libwebp's progress report: 0 ends the encode. */
static int webp_go_on(int percent, const WebPPicture *picture) {
    (void)percent;
    return !cf_stop_requested(picture->user_data);
}

static int webp_config(WebPConfig *config, const CfWebpOptions *options) {
    if (!WebPConfigPreset(config, WEBP_PRESET_DEFAULT, options->quality)) return 0;
    config->method = options->method < 0 ? 0 : (options->method > 6 ? 6 : options->method);
    if (options->lossless) {
        config->lossless = 1;
        config->exact = options->exact;
    }
    if (options->near_lossless >= 0 && options->near_lossless < 100) {
        config->lossless = 1;
        config->near_lossless = options->near_lossless;
    }
    config->thread_level = options->threads ? 1 : 0;
    config->use_sharp_yuv = options->sharp_yuv;
    config->alpha_quality = options->alpha_quality;
    return WebPValidateConfig(config);
}

int cf_webp_encode(const uint8_t *pixels, uint32_t width, uint32_t height, uint32_t channels, const CfWebpOptions *options,
                   const CfMeta *meta, uint8_t **out, size_t *out_size, char *err, size_t errlen) {
    *out = NULL;
    *out_size = 0;
    if (width > WEBP_MAX_DIMENSION || height > WEBP_MAX_DIMENSION) {
        set_err(err, errlen, "WebP pictures are at most 16383 x 16383 pixels.%s", NULL);
        return -1;
    }
    WebPConfig config;
    if (!webp_config(&config, options)) {
        set_err(err, errlen, "Invalid WebP settings.%s", NULL);
        return -1;
    }

    WebPPicture picture;
    if (!WebPPictureInit(&picture)) return -1;
    picture.width = (int)width;
    picture.height = (int)height;
    picture.use_argb = config.lossless ? 1 : 0;
    int ok;
    if (channels == 4) ok = WebPPictureImportRGBA(&picture, pixels, (int)(width * 4));
    else if (channels == 3) ok = WebPPictureImportRGB(&picture, pixels, (int)(width * 3));
    else {
        set_err(err, errlen, "Unsupported pixel layout for WebP.%s", NULL);
        return -1;
    }
    if (!ok) {
        WebPPictureFree(&picture);
        set_err(err, errlen, "WebP: %s.", "out of memory");
        return -1;
    }
    WebPMemoryWriter writer;
    WebPMemoryWriterInit(&writer);
    picture.writer = webp_writer;
    picture.custom_ptr = &writer;
    picture.progress_hook = webp_go_on;
    picture.user_data = (void *)cf_stop_flag();
    ok = WebPEncode(&config, &picture);
    WebPEncodingError error = picture.error_code;
    WebPPictureFree(&picture);
    if (!ok) {
        WebPMemoryWriterClear(&writer);
        set_err(err, errlen, "WebP: %s.", webp_error_text(error));
        return -1;
    }

    int has_meta = meta && ((meta->icc && meta->icc_size) || (meta->exif && meta->exif_size) || (meta->xmp && meta->xmp_size));
    if (!has_meta) {
        *out = writer.mem; /* allocated by libwebp's WebPMalloc (malloc in this static build) */
        *out_size = writer.size;
        return 0;
    }

    /* Wrap the bitstream with its metadata chunks (VP8X + ICCP / EXIF / XMP). */
    WebPMux *mux = WebPMuxNew();
    WebPData image = {writer.mem, writer.size};
    int status = mux ? WebPMuxSetImage(mux, &image, 1) : WEBP_MUX_MEMORY_ERROR;
    if (status == WEBP_MUX_OK && meta->icc && meta->icc_size) {
        WebPData chunk = {meta->icc, meta->icc_size};
        status = WebPMuxSetChunk(mux, "ICCP", &chunk, 1);
    }
    if (status == WEBP_MUX_OK && meta->exif && meta->exif_size) {
        WebPData chunk = {meta->exif, meta->exif_size};
        status = WebPMuxSetChunk(mux, "EXIF", &chunk, 1);
    }
    if (status == WEBP_MUX_OK && meta->xmp && meta->xmp_size) {
        WebPData chunk = {meta->xmp, meta->xmp_size};
        status = WebPMuxSetChunk(mux, "XMP ", &chunk, 1);
    }
    WebPData assembled = {NULL, 0};
    if (status == WEBP_MUX_OK) status = WebPMuxAssemble(mux, &assembled);
    if (mux) WebPMuxDelete(mux);
    WebPMemoryWriterClear(&writer);
    if (status != WEBP_MUX_OK || !assembled.bytes) {
        WebPDataClear(&assembled);
        set_err(err, errlen, "WebP: the metadata could not be written.%s", NULL);
        return -1;
    }
    *out = (uint8_t *)assembled.bytes;
    *out_size = assembled.size;
    return 0;
}

int cf_webp_encode_yuv420(const uint8_t *y, const uint8_t *u, const uint8_t *v, uint32_t width, uint32_t height, uint32_t y_stride,
                          uint32_t uv_stride, const CfWebpOptions *options, const CfMeta *meta, uint8_t **out, size_t *out_size, char *err,
                          size_t errlen) {
    *out = NULL;
    *out_size = 0;
    if (width > WEBP_MAX_DIMENSION || height > WEBP_MAX_DIMENSION) {
        set_err(err, errlen, "WebP pictures are at most 16383 x 16383 pixels.%s", NULL);
        return -1;
    }
    WebPConfig config;
    if (!WebPConfigPreset(&config, WEBP_PRESET_DEFAULT, options->quality)) return -1;
    config.method = options->method < 0 ? 0 : (options->method > 6 ? 6 : options->method);
    config.thread_level = options->threads ? 1 : 0;
    config.alpha_quality = options->alpha_quality;
    if (!WebPValidateConfig(&config)) return -1;
    WebPPicture picture;
    if (!WebPPictureInit(&picture)) return -1;
    picture.width = (int)width;
    picture.height = (int)height;
    picture.use_argb = 0;
    picture.colorspace = WEBP_YUV420;
    /* The planes are the caller's: the encoder only reads them. */
    picture.y = (uint8_t *)y;
    picture.u = (uint8_t *)u;
    picture.v = (uint8_t *)v;
    picture.y_stride = (int)y_stride;
    picture.uv_stride = (int)uv_stride;
    WebPMemoryWriter writer;
    WebPMemoryWriterInit(&writer);
    picture.writer = webp_writer;
    picture.custom_ptr = &writer;
    picture.progress_hook = webp_go_on;
    picture.user_data = (void *)cf_stop_flag();
    int ok = WebPEncode(&config, &picture);
    WebPEncodingError error = picture.error_code;
    /* Not WebPPictureFree: the planes do not belong to the picture. */
    if (!ok) {
        WebPMemoryWriterClear(&writer);
        set_err(err, errlen, "WebP: %s.", webp_error_text(error));
        return -1;
    }
    int has_meta = meta && ((meta->icc && meta->icc_size) || (meta->exif && meta->exif_size) || (meta->xmp && meta->xmp_size));
    if (!has_meta) {
        *out = writer.mem;
        *out_size = writer.size;
        return 0;
    }
    WebPMux *mux = WebPMuxNew();
    WebPData image = {writer.mem, writer.size};
    int status = mux ? WebPMuxSetImage(mux, &image, 1) : WEBP_MUX_MEMORY_ERROR;
    if (status == WEBP_MUX_OK && meta->icc && meta->icc_size) {
        WebPData chunk = {meta->icc, meta->icc_size};
        status = WebPMuxSetChunk(mux, "ICCP", &chunk, 1);
    }
    if (status == WEBP_MUX_OK && meta->exif && meta->exif_size) {
        WebPData chunk = {meta->exif, meta->exif_size};
        status = WebPMuxSetChunk(mux, "EXIF", &chunk, 1);
    }
    if (status == WEBP_MUX_OK && meta->xmp && meta->xmp_size) {
        WebPData chunk = {meta->xmp, meta->xmp_size};
        status = WebPMuxSetChunk(mux, "XMP ", &chunk, 1);
    }
    WebPData assembled = {NULL, 0};
    if (status == WEBP_MUX_OK) status = WebPMuxAssemble(mux, &assembled);
    if (mux) WebPMuxDelete(mux);
    WebPMemoryWriterClear(&writer);
    if (status != WEBP_MUX_OK || !assembled.bytes) {
        WebPDataClear(&assembled);
        set_err(err, errlen, "WebP: the metadata could not be written.%s", NULL);
        return -1;
    }
    *out = (uint8_t *)assembled.bytes;
    *out_size = assembled.size;
    return 0;
}

/* An animated WebP, built from whole RGBA frames in order. */
struct CfWebpAnim {
    WebPAnimEncoder *encoder;
    WebPConfig config;
    int width, height;
};

void cf_webp_anim_free(CfWebpAnim *anim) {
    if (!anim) return;
    WebPAnimEncoderDelete(anim->encoder);
    free(anim);
}

CfWebpAnim *cf_webp_anim_new(uint32_t width, uint32_t height, int loops, const CfWebpOptions *options) {
    if (!width || !height || width > WEBP_MAX_DIMENSION || height > WEBP_MAX_DIMENSION) return NULL;
    CfWebpAnim *anim = (CfWebpAnim *)calloc(1, sizeof(*anim));
    WebPAnimEncoderOptions settings;
    if (!anim || !webp_config(&anim->config, options) || !WebPAnimEncoderOptionsInit(&settings)) {
        free(anim);
        return NULL;
    }
    settings.anim_params.loop_count = loops;
    settings.allow_mixed = !anim->config.lossless; /* flat drawings are smaller lossless, filmed frames lossy: per frame */
    anim->width = (int)width;
    anim->height = (int)height;
    anim->encoder = WebPAnimEncoderNew(anim->width, anim->height, &settings);
    if (!anim->encoder) {
        free(anim);
        return NULL;
    }
    return anim;
}

int cf_webp_anim_add(CfWebpAnim *anim, const uint8_t *rgba, int start_ms) {
    WebPPicture picture;
    if (!WebPPictureInit(&picture)) return -1;
    picture.width = anim->width;
    picture.height = anim->height;
    picture.use_argb = 1;
    int ok = WebPPictureImportRGBA(&picture, rgba, anim->width * 4) && WebPAnimEncoderAdd(anim->encoder, &picture, start_ms, &anim->config);
    WebPPictureFree(&picture);
    return ok ? 0 : -1;
}

int cf_webp_anim_finish(CfWebpAnim *anim, int end_ms, uint8_t **out, size_t *out_size, char *err, size_t errlen) {
    WebPData file;
    WebPDataInit(&file);
    if (!WebPAnimEncoderAdd(anim->encoder, NULL, end_ms, NULL) || !WebPAnimEncoderAssemble(anim->encoder, &file)) {
        set_err(err, errlen, "WebP: %s", WebPAnimEncoderGetError(anim->encoder));
        WebPDataClear(&file);
        return -1;
    }
    *out = (uint8_t *)file.bytes;
    *out_size = file.size;
    return 0;
}

/* ------------------------------------------------------------------------------------------------------- HEIF */

static INIT_ONCE heif_once = INIT_ONCE_STATIC_INIT;

static BOOL CALLBACK heif_init_once(PINIT_ONCE once, PVOID param, PVOID *context) {
    (void)once;
    (void)param;
    (void)context;
    /* libheif loads every DLL in its plugin folder, and vcpkg builds it with an empty one: the root of the current drive,
     * where a USB stick or a disk image can have anything. "|" cannot be a folder. */
    _putenv_s("LIBHEIF_PLUGIN_PATH", "|");
    heif_init(NULL);
    cf_hevc_register();
    return TRUE;
}

static void heif_ready(void) { InitOnceExecuteOnce(&heif_once, heif_init_once, NULL, NULL); }

int cf_heif_info(const uint8_t *data, size_t size, uint32_t *width, uint32_t *height) {
    heif_ready();
    struct heif_context *ctx = heif_context_alloc();
    if (!ctx) return -1;
    struct heif_image_handle *handle = NULL;
    struct heif_error e = heif_context_read_from_memory_without_copy(ctx, data, size, NULL);
    if (e.code == heif_error_Ok) e = heif_context_get_primary_image_handle(ctx, &handle);
    int rc = -1;
    if (e.code == heif_error_Ok && handle) {
        /* The size as displayed: irot is applied by the decoder, so ask for the transformed size. */
        *width = (uint32_t)heif_image_handle_get_width(handle);
        *height = (uint32_t)heif_image_handle_get_height(handle);
        rc = 0;
        heif_image_handle_release(handle);
    }
    heif_context_free(ctx);
    return rc;
}

static void heif_metadata(struct heif_image_handle *handle, CfImage *out) {
    heif_item_id ids[8];
    int count = heif_image_handle_get_list_of_metadata_block_IDs(handle, "Exif", ids, 8);
    if (count > 0) {
        size_t size = heif_image_handle_get_metadata_size(handle, ids[0]);
        uint8_t *buffer = size ? (uint8_t *)malloc(size) : NULL;
        if (buffer && heif_image_handle_get_metadata(handle, ids[0], buffer).code == heif_error_Ok) set_exif(out, buffer, size);
        free(buffer);
    }
    count = heif_image_handle_get_list_of_metadata_block_IDs(handle, "mime", ids, 8);
    for (int i = 0; i < count && !out->xmp; i++) {
        const char *type = heif_image_handle_get_metadata_content_type(handle, ids[i]);
        if (!type || strcmp(type, "application/rdf+xml") != 0) continue;
        size_t size = heif_image_handle_get_metadata_size(handle, ids[i]);
        uint8_t *buffer = size ? (uint8_t *)malloc(size) : NULL;
        if (buffer && heif_image_handle_get_metadata(handle, ids[i], buffer).code == heif_error_Ok) {
            out->xmp = buffer;
            out->xmp_size = size;
        } else {
            free(buffer);
        }
    }
    enum heif_color_profile_type type = heif_image_handle_get_color_profile_type(handle);
    if (type == heif_color_profile_type_prof || type == heif_color_profile_type_rICC) {
        size_t size = heif_image_handle_get_raw_color_profile_size(handle);
        uint8_t *buffer = size ? (uint8_t *)malloc(size) : NULL;
        if (buffer && heif_image_handle_get_raw_color_profile(handle, buffer).code == heif_error_Ok) {
            out->icc = buffer;
            out->icc_size = size;
        } else {
            free(buffer);
        }
    }
}

/* A HEIF file open at its main picture. */
typedef struct {
    struct heif_context *ctx;
    struct heif_image_handle *handle;
    struct heif_decoding_options *options;
    heif_image_tiling tiling;
} HeifFile;

static void heif_close(HeifFile *f) {
    if (f->options) heif_decoding_options_free(f->options);
    if (f->handle) heif_image_handle_release(f->handle);
    if (f->ctx) heif_context_free(f->ctx);
    memset(f, 0, sizeof(*f));
}

static int heif_open(HeifFile *f, const char *decoder, const uint8_t *data, size_t size, int threads, char *err, size_t errlen) {
    memset(f, 0, sizeof(*f));
    heif_ready();
    f->ctx = heif_context_alloc();
    if (!f->ctx) return -1;
    heif_context_set_max_decoding_threads(f->ctx, threads > 0 ? threads : 1);
    struct heif_error e = heif_context_read_from_memory_without_copy(f->ctx, data, size, NULL);
    if (e.code == heif_error_Ok) e = heif_context_get_primary_image_handle(f->ctx, &f->handle);
    if (e.code != heif_error_Ok) {
        set_err(err, errlen, "HEIF: %s", e.message);
        heif_close(f);
        return -1;
    }
    f->options = heif_decoding_options_alloc();
    if (!f->options) {
        heif_close(f);
        return -1;
    }
    f->options->convert_hdr_to_8bit = 1;
    f->options->decoder_id = decoder;
    /* A photo in tiles (a phone's) is decoded tile by tile, each on one thread; one in a single piece may split. */
    if (heif_image_handle_get_image_tiling(f->handle, 0, &f->tiling).code != heif_error_Ok) f->tiling.num_columns = f->tiling.num_rows = 1;
    if (f->tiling.num_columns * f->tiling.num_rows <= 1) f->options->num_codec_threads = threads;
    return 0;
}

int cf_heif_decode_by(const char *decoder, const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen) {
    memset(out, 0, sizeof(*out));
    HeifFile file;
    if (heif_open(&file, decoder, data, size, threads, err, errlen) != 0) return -1;
    struct heif_image *image = NULL;
    int rc = -1;
    int alpha = heif_image_handle_has_alpha_channel(file.handle);
    struct heif_error e = heif_decode_image(file.handle, &image, heif_colorspace_RGB, alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB, file.options);
    if (e.code != heif_error_Ok || !image) {
        set_err(err, errlen, "HEIF: %s", e.message);
        goto done;
    }
    int stride = 0;
    const uint8_t *plane = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
    int w = heif_image_get_width(image, heif_channel_interleaved);
    int h = heif_image_get_height(image, heif_channel_interleaved);
    if (!plane || w <= 0 || h <= 0) {
        set_err(err, errlen, "HEIF: the decoded picture is empty.%s", NULL);
        goto done;
    }
    out->width = (uint32_t)w;
    out->height = (uint32_t)h;
    out->channels = alpha ? 4 : 3;
    out->orientation = 1; /* irot/imir were applied */
    size_t row = (size_t)w * out->channels;
    out->pixels_size = row * (size_t)h;
    out->pixels = cf_rust_alloc(out->pixels_size);
    if (!out->pixels) {
        set_err(err, errlen, "Out of memory.%s", NULL);
        goto done;
    }
    for (int y = 0; y < h; y++) memcpy(out->pixels + row * (size_t)y, plane + (size_t)stride * (size_t)y, row);
    heif_metadata(file.handle, out);
    rc = 0;
done:
    if (rc != 0) cf_image_free(out);
    if (image) heif_image_release(image);
    heif_close(&file);
    return rc;
}

/* Colors as JPEG stores them: full range with BT.601's matrix (also what an unnamed matrix means). */
static int jpeg_colors(const heif_color_profile_nclx *nclx) {
    return nclx->full_range_flag && (nclx->matrix_coefficients == heif_matrix_coefficients_unspecified || nclx->matrix_coefficients == heif_matrix_coefficients_ITU_R_BT_470_6_System_B_G ||
                                     nclx->matrix_coefficients == heif_matrix_coefficients_ITU_R_BT_601_6);
}

/* `image` is 8-bit 4:2:0 in JPEG's colors. */
static int jpeg_planes(const struct heif_image *image) {
    if (heif_image_get_colorspace(image) != heif_colorspace_YCbCr || heif_image_get_chroma_format(image) != heif_chroma_420) return 0;
    if (heif_image_get_bits_per_pixel_range(image, heif_channel_Y) != 8 || heif_image_get_bits_per_pixel_range(image, heif_channel_Cb) != 8) return 0;
    heif_color_profile_nclx *nclx = NULL;
    struct heif_error e = heif_image_get_nclx_color_profile(image, &nclx);
    if (e.code == heif_error_Color_profile_does_not_exist) return 1; /* full range, and nothing is named */
    if (e.code != heif_error_Ok || !nclx) return 0;
    int plain = jpeg_colors(nclx);
    heif_nclx_color_profile_free(nclx);
    return plain;
}

/* A picture's own Y, Cb and Cr planes, one after another in out->pixels (chroma at half the size), when they are what
 * JPEG stores: 8-bit 4:2:0, full range, BT.601, no transparency. That is what phones write; libheif's conversion to
 * RGB costs a third as much as the decoding, and the outputs that store the same planes need none. Returns 1 when the
 * picture is something else, or does not decode: cf_heif_decode takes it.
 *
 * libheif turns every picture whose color names are not sRGB's (an iPhone's say Display P3) into its own idea of plain
 * YCbCr, through RGB and back. Asked for unnamed colors it leaves the picture as it is coded, but for the range: that
 * one the file's own names tell, or the decoder. */
int cf_heif_decode_planes(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen) {
    memset(out, 0, sizeof(*out));
    HeifFile file;
    if (heif_open(&file, NULL, data, size, threads, err, errlen) != 0) return -1;
    struct heif_image *image = NULL;
    int rc = 1;
    enum heif_colorspace colorspace = heif_colorspace_undefined;
    enum heif_chroma chroma = heif_chroma_undefined;
    heif_color_profile_nclx *named = NULL, *as_coded = heif_nclx_color_profile_alloc();
    if (!as_coded) goto done;
    as_coded->color_primaries = heif_color_primaries_unspecified;
    as_coded->transfer_characteristics = heif_transfer_characteristic_unspecified;
    as_coded->matrix_coefficients = heif_matrix_coefficients_unspecified;
    as_coded->full_range_flag = 1;
    file.options->output_image_nclx_profile = as_coded;
    if (heif_image_handle_get_nclx_color_profile(file.handle, &named).code != heif_error_Ok) named = NULL;
    if (named && !jpeg_colors(named)) goto done;
    if (heif_image_handle_has_alpha_channel(file.handle) || heif_image_handle_get_luma_bits_per_pixel(file.handle) != 8) goto done;
    if (heif_image_handle_get_preferred_decoding_colorspace(file.handle, &colorspace, &chroma).code != heif_error_Ok) goto done;
    if (colorspace != heif_colorspace_YCbCr || chroma != heif_chroma_420) goto done;
    /* The colors are known only from a decoded piece (when no colr box names them): look at one tile first, so that a
     * picture for the other path is not decoded twice. */
    int tiled = file.tiling.num_columns * file.tiling.num_rows > 1;
    if (tiled) {
        if (heif_image_handle_decode_image_tile(file.handle, &image, heif_colorspace_undefined, heif_chroma_undefined, file.options, 0, 0).code != heif_error_Ok || !image) goto done;
        int plain = jpeg_planes(image);
        heif_image_release(image);
        image = NULL;
        if (!plain || !(named || cf_hevc_full_range())) goto done;
    }
    if (heif_decode_image(file.handle, &image, heif_colorspace_undefined, heif_chroma_undefined, file.options).code != heif_error_Ok || !image || !jpeg_planes(image)) goto done;
    if (!tiled && !(named || cf_hevc_full_range())) goto done;

    int w = heif_image_get_width(image, heif_channel_Y), h = heif_image_get_height(image, heif_channel_Y);
    int cw = (w + 1) / 2, ch = (h + 1) / 2;
    if (w <= 0 || h <= 0 || heif_image_get_width(image, heif_channel_Cb) != cw || heif_image_get_height(image, heif_channel_Cb) != ch) goto done;
    size_t luma = (size_t)w * h, half = (size_t)cw * ch;
    out->pixels_size = luma + 2 * half;
    out->pixels = cf_rust_alloc(out->pixels_size);
    if (!out->pixels) goto done;
    static const enum heif_channel channels[3] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
    uint8_t *to = out->pixels;
    for (int i = 0; i < 3; i++) {
        size_t stride = 0;
        const uint8_t *from = heif_image_get_plane_readonly2(image, channels[i], &stride);
        if (!from) goto done;
        int columns = i ? cw : w, rows = i ? ch : h;
        for (int y = 0; y < rows; y++, to += columns) memcpy(to, from + stride * (size_t)y, (size_t)columns);
    }
    out->width = (uint32_t)w;
    out->height = (uint32_t)h;
    out->channels = 1;
    out->orientation = 1; /* irot/imir were applied */
    heif_metadata(file.handle, out);
    rc = 0;
done:
    if (rc != 0) cf_image_free(out);
    if (image) heif_image_release(image);
    if (named) heif_nclx_color_profile_free(named);
    if (as_coded) heif_nclx_color_profile_free(as_coded);
    heif_close(&file);
    return rc;
}

/* FFmpeg's HEVC decoder first (cf_hevc.c), then libde265 for a stream it refuses. */
int cf_heif_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen) {
    if (cf_heif_decode_by(NULL, data, size, threads, out, err, errlen) == 0) return 0;
    return cf_heif_decode_by("libde265", data, size, threads, out, err, errlen);
}

/* ------------------------------------------------------------------------------------------------------- AVIF */

/* irot (anticlockwise quarter turns) then imir, as the EXIF orientation that does the same. */
static uint32_t avif_orientation(const avifImage *image) {
    int turns = (image->transformFlags & AVIF_TRANSFORM_IROT) ? (image->irot.angle & 3) : 0;
    int mirror = -1;
    if (image->transformFlags & AVIF_TRANSFORM_IMIR) mirror = image->imir.axis; /* 0: top-bottom flip, 1: left-right */
    /* EXIF: 1 none, 2 flip horizontal, 3 rotate 180, 4 flip vertical, 5 transpose, 6 rotate 90 CW, 7 transverse,
     * 8 rotate 90 CCW. */
    static const uint32_t plain[4] = {1, 8, 3, 6};
    if (mirror < 0) return plain[turns];
    /* Rotation then a mirror: mirroring about the horizontal axis (axis 0) after r turns. */
    static const uint32_t top_bottom[4] = {4, 5, 2, 7};
    static const uint32_t left_right[4] = {2, 7, 4, 5};
    return mirror == 0 ? top_bottom[turns] : left_right[turns];
}

int cf_avif_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen) {
    memset(out, 0, sizeof(*out));
    avifDecoder *decoder = avifDecoderCreate();
    if (!decoder) return -1;
    decoder->maxThreads = threads > 0 ? threads : 1;
    decoder->strictFlags = AVIF_STRICT_DISABLED;
    avifRGBImage rgb;
    memset(&rgb, 0, sizeof(rgb));
    int rc = -1;
    avifResult r = avifDecoderSetIOMemory(decoder, data, size);
    if (r == AVIF_RESULT_OK) r = avifDecoderParse(decoder);
    if (r == AVIF_RESULT_OK) r = avifDecoderNextImage(decoder);
    if (r != AVIF_RESULT_OK) {
        set_err(err, errlen, "AVIF: %s", avifResultToString(r));
        goto done;
    }
    avifImage *image = decoder->image;
    avifRGBImageSetDefaults(&rgb, image);
    rgb.format = image->alphaPlane ? AVIF_RGB_FORMAT_RGBA : AVIF_RGB_FORMAT_RGB;
    rgb.depth = 8;
    r = avifRGBImageAllocatePixels(&rgb);
    if (r == AVIF_RESULT_OK) r = avifImageYUVToRGB(image, &rgb);
    if (r != AVIF_RESULT_OK) {
        set_err(err, errlen, "AVIF: %s", avifResultToString(r));
        goto done;
    }
    out->width = rgb.width;
    out->height = rgb.height;
    out->channels = image->alphaPlane ? 4 : 3;
    out->orientation = avif_orientation(image);
    size_t row = (size_t)rgb.width * out->channels;
    out->pixels_size = row * rgb.height;
    out->pixels = cf_rust_alloc(out->pixels_size);
    if (!out->pixels) {
        set_err(err, errlen, "Out of memory.%s", NULL);
        goto done;
    }
    for (uint32_t y = 0; y < rgb.height; y++) memcpy(out->pixels + row * y, rgb.pixels + (size_t)rgb.rowBytes * y, row);
    if (image->icc.size) {
        out->icc = copy_bytes(image->icc.data, image->icc.size);
        out->icc_size = out->icc ? image->icc.size : 0;
    }
    if (image->exif.size) set_exif(out, image->exif.data, image->exif.size);
    if (image->xmp.size) {
        out->xmp = copy_bytes(image->xmp.data, image->xmp.size);
        out->xmp_size = out->xmp ? image->xmp.size : 0;
    }
    rc = 0;
done:
    if (rc != 0) cf_image_free(out);
    avifRGBImageFreePixels(&rgb);
    avifDecoderDestroy(decoder);
    return rc;
}

/* ------------------------------------------------------------------------------------------------------- JPEG XL */

int cf_jxl_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen) {
    memset(out, 0, sizeof(*out));
    JxlDecoder *decoder = JxlDecoderCreate(NULL);
    void *runner = JxlThreadParallelRunnerCreate(NULL, threads > 0 ? (size_t)threads : 1);
    int rc = -1;
    if (!decoder || !runner) goto done;
    if (JxlDecoderSetParallelRunner(decoder, JxlThreadParallelRunner, runner) != JXL_DEC_SUCCESS) goto done;
    if (JxlDecoderSubscribeEvents(decoder, JXL_DEC_BASIC_INFO | JXL_DEC_COLOR_ENCODING | JXL_DEC_FULL_IMAGE) != JXL_DEC_SUCCESS) goto done;
    JxlDecoderSetInput(decoder, data, size);
    JxlDecoderCloseInput(decoder);
    JxlBasicInfo info;
    JxlPixelFormat format = {3, JXL_TYPE_UINT8, JXL_NATIVE_ENDIAN, 0};
    for (;;) {
        JxlDecoderStatus status = JxlDecoderProcessInput(decoder);
        if (status == JXL_DEC_ERROR) {
            set_err(err, errlen, "The JPEG XL file is damaged.%s", NULL);
            goto done;
        } else if (status == JXL_DEC_NEED_MORE_INPUT) {
            set_err(err, errlen, "The JPEG XL file is truncated.%s", NULL);
            goto done;
        } else if (status == JXL_DEC_BASIC_INFO) {
            if (JxlDecoderGetBasicInfo(decoder, &info) != JXL_DEC_SUCCESS) goto done;
            if ((uint64_t)info.xsize * info.ysize > CF_MAX_PIXELS) {
                set_err(err, errlen, "The picture is too large: over the 1000 MP ConvertForm handles.%s", NULL);
                goto done;
            }
            out->width = info.xsize;
            out->height = info.ysize;
            out->channels = info.alpha_bits ? 4 : (info.num_color_channels == 1 ? 1 : 3);
            out->orientation = 1; /* the decoder turns the picture upright */
            format.num_channels = out->channels;
        } else if (status == JXL_DEC_COLOR_ENCODING) {
            size_t icc_size = 0;
            if (JxlDecoderGetICCProfileSize(decoder, JXL_COLOR_PROFILE_TARGET_DATA, &icc_size) == JXL_DEC_SUCCESS && icc_size) {
                out->icc = (uint8_t *)malloc(icc_size);
                if (out->icc && JxlDecoderGetColorAsICCProfile(decoder, JXL_COLOR_PROFILE_TARGET_DATA, out->icc, icc_size) == JXL_DEC_SUCCESS) {
                    out->icc_size = icc_size;
                } else {
                    free(out->icc);
                    out->icc = NULL;
                }
            }
        } else if (status == JXL_DEC_NEED_IMAGE_OUT_BUFFER) {
            size_t buffer_size = 0;
            if (JxlDecoderImageOutBufferSize(decoder, &format, &buffer_size) != JXL_DEC_SUCCESS) goto done;
            out->pixels = cf_rust_alloc(buffer_size);
            out->pixels_size = buffer_size;
            if (!out->pixels || JxlDecoderSetImageOutBuffer(decoder, &format, out->pixels, buffer_size) != JXL_DEC_SUCCESS) goto done;
        } else if (status == JXL_DEC_FULL_IMAGE) {
            /* The first frame. An animation's later ones are not needed (each would want a buffer of its own). */
            break;
        } else if (status == JXL_DEC_SUCCESS) {
            break;
        }
    }
    rc = (out->pixels && out->pixels_size == (size_t)out->width * out->height * out->channels) ? 0 : -1;
    if (rc != 0) set_err(err, errlen, "The JPEG XL file could not be read.%s", NULL);
done:
    if (rc != 0) cf_image_free(out);
    if (runner) JxlThreadParallelRunnerDestroy(runner);
    if (decoder) JxlDecoderDestroy(decoder);
    return rc;
}

/* Runs the encoder to the end, growing the output buffer. */
static int jxl_drain(JxlEncoder *encoder, uint8_t **out, size_t *out_size) {
    size_t capacity = 1 << 16, used = 0;
    uint8_t *buffer = (uint8_t *)malloc(capacity);
    if (!buffer) return -1;
    for (;;) {
        uint8_t *next = buffer + used;
        size_t avail = capacity - used;
        JxlEncoderStatus status = JxlEncoderProcessOutput(encoder, &next, &avail);
        used = (size_t)(next - buffer);
        if (status == JXL_ENC_SUCCESS) break;
        if (status != JXL_ENC_NEED_MORE_OUTPUT) {
            free(buffer);
            return -1;
        }
        capacity *= 2;
        uint8_t *grown = (uint8_t *)realloc(buffer, capacity);
        if (!grown) {
            free(buffer);
            return -1;
        }
        buffer = grown;
    }
    *out = buffer;
    *out_size = used;
    return 0;
}

static void jxl_add_metadata(JxlEncoder *encoder, const CfMeta *meta) {
    if (!meta) return;
    int any = (meta->exif && meta->exif_size) || (meta->xmp && meta->xmp_size);
    if (!any) return;
    JxlEncoderUseBoxes(encoder);
    if (meta->exif && meta->exif_size) {
        /* The Exif box starts with the offset of the TIFF header: zero here. */
        size_t size = meta->exif_size + 4;
        uint8_t *box = (uint8_t *)malloc(size);
        if (box) {
            memset(box, 0, 4);
            memcpy(box + 4, meta->exif, meta->exif_size);
            JxlEncoderAddBox(encoder, "Exif", box, size, JXL_FALSE);
            free(box);
        }
    }
    if (meta->xmp && meta->xmp_size) JxlEncoderAddBox(encoder, "xml ", meta->xmp, meta->xmp_size, JXL_FALSE);
    JxlEncoderCloseBoxes(encoder);
}

/* libjxl's thread runner, which starts no further step once the batch was stopped: the encoder ends with an error. */
typedef struct {
    void *threads;
    const void *stop;
} JxlRunner;

static JxlParallelRetCode jxl_run(void *runner_opaque, void *jpegxl_opaque, JxlParallelRunInit init, JxlParallelRunFunction func,
                                  uint32_t start, uint32_t end) {
    const JxlRunner *runner = (const JxlRunner *)runner_opaque;
    if (cf_stop_requested(runner->stop)) return JXL_PARALLEL_RET_RUNNER_ERROR;
    return JxlThreadParallelRunner(runner->threads, jpegxl_opaque, init, func, start, end);
}

int cf_jxl_encode(const uint8_t *pixels, uint32_t width, uint32_t height, uint32_t channels, const CfJxlOptions *options, const CfMeta *meta,
                  uint8_t **out, size_t *out_size, char *err, size_t errlen) {
    *out = NULL;
    *out_size = 0;
    JxlEncoder *encoder = JxlEncoderCreate(NULL);
    void *runner = JxlThreadParallelRunnerCreate(NULL, options->threads > 0 ? (size_t)options->threads : 1);
    JxlRunner stoppable = {runner, cf_stop_flag()};
    int rc = -1;
    if (!encoder || !runner) goto done;
    if (JxlEncoderSetParallelRunner(encoder, jxl_run, &stoppable) != JXL_ENC_SUCCESS) goto done;
    int lossless = options->distance <= 0.0f;
    JxlBasicInfo info;
    JxlEncoderInitBasicInfo(&info);
    info.xsize = width;
    info.ysize = height;
    info.bits_per_sample = 8;
    info.num_color_channels = channels == 1 ? 1 : 3;
    info.alpha_bits = channels == 4 ? 8 : 0;
    info.num_extra_channels = channels == 4 ? 1 : 0;
    info.uses_original_profile = lossless ? JXL_TRUE : JXL_FALSE;
    if (JxlEncoderSetBasicInfo(encoder, &info) != JXL_ENC_SUCCESS) goto done;
    if (meta && meta->icc && meta->icc_size) {
        if (JxlEncoderSetICCProfile(encoder, meta->icc, meta->icc_size) != JXL_ENC_SUCCESS) goto plain_srgb;
    } else {
    plain_srgb:;
        JxlColorEncoding color;
        JxlColorEncodingSetToSRGB(&color, channels == 1 ? JXL_TRUE : JXL_FALSE);
        if (JxlEncoderSetColorEncoding(encoder, &color) != JXL_ENC_SUCCESS) goto done;
    }
    JxlEncoderFrameSettings *settings = JxlEncoderFrameSettingsCreate(encoder, NULL);
    if (!settings) goto done;
    JxlEncoderFrameSettingsSetOption(settings, JXL_ENC_FRAME_SETTING_EFFORT, options->effort < 1 ? 1 : (options->effort > 10 ? 10 : options->effort));
    if (lossless) JxlEncoderSetFrameLossless(settings, JXL_TRUE);
    else JxlEncoderSetFrameDistance(settings, options->distance);
    jxl_add_metadata(encoder, meta);
    JxlPixelFormat format = {channels, JXL_TYPE_UINT8, JXL_NATIVE_ENDIAN, 0};
    if (JxlEncoderAddImageFrame(settings, &format, pixels, (size_t)width * height * channels) != JXL_ENC_SUCCESS) goto done;
    JxlEncoderCloseInput(encoder);
    rc = jxl_drain(encoder, out, out_size);
done:
    if (rc != 0) set_err(err, errlen, "The JPEG XL encoder failed.%s", NULL);
    if (runner) JxlThreadParallelRunnerDestroy(runner);
    if (encoder) JxlEncoderDestroy(encoder);
    return rc;
}

int cf_jxl_from_jpeg(const uint8_t *jpeg, size_t size, int effort, int threads, uint8_t **out, size_t *out_size, char *err, size_t errlen) {
    *out = NULL;
    *out_size = 0;
    JxlEncoder *encoder = JxlEncoderCreate(NULL);
    void *runner = JxlThreadParallelRunnerCreate(NULL, threads > 0 ? (size_t)threads : 1);
    JxlRunner stoppable = {runner, cf_stop_flag()};
    int rc = -1;
    if (!encoder || !runner) goto done;
    if (JxlEncoderSetParallelRunner(encoder, jxl_run, &stoppable) != JXL_ENC_SUCCESS) goto done;
    if (JxlEncoderStoreJPEGMetadata(encoder, JXL_TRUE) != JXL_ENC_SUCCESS) goto done;
    JxlEncoderFrameSettings *settings = JxlEncoderFrameSettingsCreate(encoder, NULL);
    if (!settings) goto done;
    JxlEncoderFrameSettingsSetOption(settings, JXL_ENC_FRAME_SETTING_EFFORT, effort < 1 ? 1 : (effort > 10 ? 10 : effort));
    if (JxlEncoderAddJPEGFrame(settings, jpeg, size) != JXL_ENC_SUCCESS) goto done;
    JxlEncoderCloseInput(encoder);
    rc = jxl_drain(encoder, out, out_size);
done:
    if (rc != 0) set_err(err, errlen, "This JPEG cannot be re-packed as JPEG XL losslessly.%s", NULL);
    if (runner) JxlThreadParallelRunnerDestroy(runner);
    if (encoder) JxlEncoderDestroy(encoder);
    return rc;
}

/* HEVC for libheif through FFmpeg's decoder, whose assembler for the transforms and the deblocking and SAO filters makes
 * a HEIC photo decode in a fraction of libde265's time, to the same samples. libde265 stays registered for streams
 * FFmpeg refuses (cf_heif_decode falls back to it). */
#include "cf_native.h"

#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavutil/imgutils.h>
#include <libavutil/intreadwrite.h>
#include <libavutil/pixdesc.h>
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>

typedef struct {
    AVCodecContext *codec;
    AVPacket *packet;
    AVFrame *frame;
    uint8_t *data; /* the picture's NAL units, with start codes */
    size_t size, room;
    uintptr_t user;
    int decoded;
} Hevc;

/* The range of the picture this thread decoded last: libheif may have made it full range since. */
static __declspec(thread) int full_range;

int cf_hevc_full_range(void) { return full_range; }

static const struct heif_error hevc_ok = {heif_error_Ok, heif_suberror_Unspecified, "Success"};

static struct heif_error hevc_fail(const char *message) {
    struct heif_error e = {heif_error_Decoder_plugin_error, heif_suberror_Unspecified, message};
    return e;
}

static const char *hevc_name(void) { return "FFmpeg HEVC"; }

/* Above libde265's 100. */
static int hevc_supports(enum heif_compression_format format) { return format == heif_compression_HEVC ? 200 : 0; }

static int hevc_supports2(const heif_decoder_plugin_compressed_format_description *format) { return hevc_supports(format->format); }

static void hevc_free(void *decoder) {
    Hevc *h = (Hevc *)decoder;
    if (!h) return;
    avcodec_free_context(&h->codec);
    av_packet_free(&h->packet);
    av_frame_free(&h->frame);
    av_free(h->data);
    free(h);
}

static struct heif_error hevc_new2(void **decoder, const heif_decoder_plugin_options *options) {
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_HEVC);
    Hevc *h = codec ? (Hevc *)calloc(1, sizeof(*h)) : NULL;
    if (!h) return hevc_fail("No HEVC decoder");
    h->codec = avcodec_alloc_context3(codec);
    h->packet = av_packet_alloc();
    h->frame = av_frame_alloc();
    if (h->codec) {
        /* One picture: only its slices can be split over threads. libheif decodes a photo's tiles side by side itself. */
        h->codec->thread_type = FF_THREAD_SLICE;
        h->codec->thread_count = options && options->num_threads > 1 ? options->num_threads : 1;
        h->codec->flags |= AV_CODEC_FLAG_UNALIGNED; /* crop exactly, whatever the alignment */
        h->codec->err_recognition = AV_EF_EXPLODE;  /* a damaged picture is an error, not a guess */
    }
    if (!h->codec || !h->packet || !h->frame || avcodec_open2(h->codec, codec, NULL) < 0) {
        hevc_free(h);
        return hevc_fail("The HEVC decoder could not start");
    }
    *decoder = h;
    return hevc_ok;
}

static struct heif_error hevc_new(void **decoder) { return hevc_new2(decoder, NULL); }

static void hevc_strict(void *decoder, int flag) {
    (void)decoder;
    (void)flag;
}

/* `data` is NAL units, each behind its 32-bit length; FFmpeg takes them behind 00 00 00 01 start codes. */
static struct heif_error hevc_push2(void *decoder, const void *data, size_t size, uintptr_t user) {
    Hevc *h = (Hevc *)decoder;
    if (h->decoded) { /* libheif keeps a tile's decoder and gives it the next picture */
        avcodec_flush_buffers(h->codec);
        h->size = 0;
        h->decoded = 0;
    }
    size_t needed = h->size + size + AV_INPUT_BUFFER_PADDING_SIZE;
    if (needed > INT32_MAX) return hevc_fail("The HEVC picture is too large");
    if (needed > h->room) {
        size_t room = needed + needed / 4;
        uint8_t *grown = (uint8_t *)av_realloc(h->data, room);
        if (!grown) return hevc_fail("Out of memory");
        h->data = grown;
        h->room = room;
    }
    uint8_t *to = h->data + h->size;
    memcpy(to, data, size);
    for (size_t at = 0; at < size;) {
        size_t length = size - at >= 4 ? AV_RB32(to + at) : SIZE_MAX;
        if (length > size - at - 4) return hevc_fail("The HEVC data is truncated");
        AV_WB32(to + at, 1);
        at += 4 + length;
    }
    h->size += size;
    h->user = user;
    return hevc_ok;
}

static struct heif_error hevc_push(void *decoder, const void *data, size_t size) { return hevc_push2(decoder, data, size, 0); }

static struct heif_error hevc_flush(void *decoder) {
    (void)decoder;
    return hevc_ok;
}

/* The decoded frame as a heif_image, with the colors its bitstream declares. */
static struct heif_error hevc_image(const AVFrame *frame, struct heif_image **out, const struct heif_security_limits *limits) {
    const AVPixFmtDescriptor *format = av_pix_fmt_desc_get(frame->format);
    if (!format || (format->flags & (AV_PIX_FMT_FLAG_HWACCEL | AV_PIX_FMT_FLAG_BE | AV_PIX_FMT_FLAG_PAL))) return hevc_fail("Unknown HEVC picture format");
    int gray = format->nb_components == 1, depth = format->comp[0].depth;
    int shift_w = format->log2_chroma_w, shift_h = format->log2_chroma_h;
    if (!gray && (format->nb_components != 3 || !(format->flags & AV_PIX_FMT_FLAG_PLANAR) || shift_w > 1 || shift_h > shift_w)) {
        return hevc_fail("Unknown HEVC picture format");
    }
    enum heif_chroma chroma = gray ? heif_chroma_monochrome : shift_h ? heif_chroma_420 : shift_w ? heif_chroma_422 : heif_chroma_444;
    struct heif_image *image = NULL;
    struct heif_error e = heif_image_create(frame->width, frame->height, gray ? heif_colorspace_monochrome : heif_colorspace_YCbCr, chroma, &image);
    if (e.code != heif_error_Ok) return e;

    static const enum heif_channel channels[3] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
    for (int i = 0; i < (gray ? 1 : 3); i++) {
        int w = i ? AV_CEIL_RSHIFT(frame->width, shift_w) : frame->width;
        int h = i ? AV_CEIL_RSHIFT(frame->height, shift_h) : frame->height;
        e = heif_image_add_plane_safe(image, channels[i], w, h, depth, limits);
        size_t stride = 0;
        uint8_t *plane = e.code == heif_error_Ok ? heif_image_get_plane2(image, channels[i], &stride) : NULL;
        if (!plane) {
            heif_image_release(image);
            return e.code != heif_error_Ok ? e : hevc_fail("Out of memory");
        }
        size_t row = (size_t)w * (depth > 8 ? 2 : 1);
        for (int y = 0; y < h; y++) memcpy(plane + stride * (size_t)y, frame->data[i] + (ptrdiff_t)frame->linesize[i] * y, row);
    }

    /* Windows' own HEIC encoder names BT.709's colors and leaves the matrix unnamed, but codes with BT.709's (measured:
     * read as BT.601, which an unnamed matrix usually means, its reds were off by 18 levels). */
    int matrix = frame->colorspace;
    if (matrix == AVCOL_SPC_UNSPECIFIED && frame->color_primaries == AVCOL_PRI_BT709) matrix = AVCOL_SPC_BT709;
    heif_color_profile_nclx *nclx = heif_nclx_color_profile_alloc();
    if (nclx) {
        heif_nclx_color_profile_set_color_primaries(nclx, (uint16_t)frame->color_primaries);
        heif_nclx_color_profile_set_transfer_characteristics(nclx, (uint16_t)frame->color_trc);
        heif_nclx_color_profile_set_matrix_coefficients(nclx, (uint16_t)matrix);
        nclx->full_range_flag = full_range = frame->color_range == AVCOL_RANGE_JPEG;
        heif_image_set_nclx_color_profile(image, nclx);
        heif_nclx_color_profile_free(nclx);
    }
    *out = image;
    return hevc_ok;
}

/* The one picture that was pushed, then none. */
static struct heif_error hevc_next2(void *decoder, struct heif_image **out, uintptr_t *user, const struct heif_security_limits *limits) {
    Hevc *h = (Hevc *)decoder;
    *out = NULL;
    if (h->decoded || !h->size) return hevc_ok;
    h->decoded = 1;
    memset(h->data + h->size, 0, AV_INPUT_BUFFER_PADDING_SIZE);
    h->packet->data = h->data;
    h->packet->size = (int)h->size;
    int ret = avcodec_send_packet(h->codec, h->packet);
    if (ret >= 0) ret = avcodec_send_packet(h->codec, NULL);
    if (ret >= 0) ret = avcodec_receive_frame(h->codec, h->frame);
    if (ret < 0) return hevc_fail("The HEVC picture could not be decoded");
    if (user) *user = h->user;
    struct heif_error e = hevc_image(h->frame, out, limits);
    av_frame_unref(h->frame);
    return e;
}

static struct heif_error hevc_next(void *decoder, struct heif_image **out, const struct heif_security_limits *limits) {
    return hevc_next2(decoder, out, NULL, limits);
}

static struct heif_error hevc_decode(void *decoder, struct heif_image **out) { return hevc_next2(decoder, out, NULL, heif_get_global_security_limits()); }

int cf_hevc_register(void) {
    static const struct heif_decoder_plugin plugin = {
        .plugin_api_version = 5,
        .get_plugin_name = hevc_name,
        .does_support_format = hevc_supports,
        .new_decoder = hevc_new,
        .free_decoder = hevc_free,
        .push_data = hevc_push,
        .decode_image = hevc_decode,
        .set_strict_decoding = hevc_strict,
        .id_name = "ffmpeg",
        .decode_next_image = hevc_next,
        .minimum_required_libheif_version = LIBHEIF_MAKE_VERSION(1, 21, 0),
        .does_support_format2 = hevc_supports2,
        .new_decoder2 = hevc_new2,
        .push_data2 = hevc_push2,
        .flush_data = hevc_flush,
        .decode_next_image2 = hevc_next2,
    };
    return heif_register_decoder_plugin(&plugin).code == heif_error_Ok ? 0 : -1;
}

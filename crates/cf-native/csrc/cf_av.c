/* FFmpeg in process: media facts (JSON), audio transcoding, loudness measurement, odd TIFFs. See cf_native.h.
 * Video conversion runs the ffmpeg program itself in worker processes (fftools, cf_ffmpeg_main). */
#include "cf_native.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <math.h>

#include <libavcodec/avcodec.h>
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavfilter/buffersrc.h>
#include <libavformat/avformat.h>
#include <libavutil/avstring.h>
#include <libavutil/channel_layout.h>
#include <libavutil/dict.h>
#include <libavutil/display.h>
#include <libavutil/imgutils.h>
#include <libavutil/opt.h>
#include <libavutil/intreadwrite.h>
#include <libavutil/pixdesc.h>
#include <libswscale/swscale.h>

extern uint8_t *cf_rust_alloc(size_t size);

static void set_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || !errlen) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(err, errlen, fmt, args);
    va_end(args);
}

static const char *av_err(int code, char *buffer, size_t size) {
    av_strerror(code, buffer, size);
    return buffer;
}

/* In-process work reports its own errors; FFmpeg's own log lines would only be noise on a console. */
void cf_av_quiet(void) { av_log_set_level(AV_LOG_QUIET); }

int cf_av_has_encoder(const char *name) { return avcodec_find_encoder_by_name(name) != NULL; }

int cf_av_has_muxer(const char *name) { return av_guess_format(name, NULL, NULL) != NULL; }

const char *cf_av_version(void) { return av_version_info(); }

/* ------------------------------------------------------------------------------------------------- JSON writer */

typedef struct Json {
    char *data;
    size_t size, capacity;
    int failed;
} Json;

static void json_raw(Json *j, const char *text, size_t length) {
    if (j->failed) return;
    if (j->size + length + 1 > j->capacity) {
        size_t capacity = j->capacity ? j->capacity * 2 : 4096;
        while (capacity < j->size + length + 1) capacity *= 2;
        char *grown = (char *)realloc(j->data, capacity);
        if (!grown) {
            j->failed = 1;
            return;
        }
        j->data = grown;
        j->capacity = capacity;
    }
    memcpy(j->data + j->size, text, length);
    j->size += length;
    j->data[j->size] = 0;
}

static void json_lit(Json *j, const char *text) { json_raw(j, text, strlen(text)); }

static void json_str(Json *j, const char *text) {
    json_raw(j, "\"", 1);
    for (const unsigned char *p = (const unsigned char *)(text ? text : ""); *p; p++) {
        char escaped[8];
        switch (*p) {
        case '"': json_raw(j, "\\\"", 2); break;
        case '\\': json_raw(j, "\\\\", 2); break;
        case '\n': json_raw(j, "\\n", 2); break;
        case '\r': json_raw(j, "\\r", 2); break;
        case '\t': json_raw(j, "\\t", 2); break;
        default:
            if (*p < 0x20) {
                snprintf(escaped, sizeof(escaped), "\\u%04x", *p);
                json_lit(j, escaped);
            } else {
                json_raw(j, (const char *)p, 1);
            }
        }
    }
    json_raw(j, "\"", 1);
}

static void json_key(Json *j, const char *key) {
    json_str(j, key);
    json_raw(j, ":", 1);
}

static void json_kv_str(Json *j, const char *key, const char *value) {
    json_key(j, key);
    json_str(j, value);
    json_raw(j, ",", 1);
}

static void json_kv_int(Json *j, const char *key, int64_t value) {
    char text[32];
    snprintf(text, sizeof(text), "%lld", (long long)value);
    json_key(j, key);
    json_lit(j, text);
    json_raw(j, ",", 1);
}

static void json_kv_num(Json *j, const char *key, double value) {
    char text[48];
    snprintf(text, sizeof(text), "%.6f", isfinite(value) ? value : 0.0); /* JSON has no NaN (a broken rotation matrix) */
    json_key(j, key);
    json_lit(j, text);
    json_raw(j, ",", 1);
}

/* Drops a trailing comma before a closing bracket. */
static void json_close(Json *j, char bracket) {
    if (!j->failed && j->size && j->data[j->size - 1] == ',') j->size--;
    json_raw(j, &bracket, 1);
    json_raw(j, ",", 1);
}

static void json_tags(Json *j, AVDictionary *dict) {
    json_key(j, "tags");
    json_raw(j, "{", 1);
    const AVDictionaryEntry *entry = NULL;
    while ((entry = av_dict_iterate(dict, entry))) json_kv_str(j, entry->key, entry->value);
    json_close(j, '}');
}

int cf_av_probe_json(const char *path, char **out_json, char *err, size_t errlen) {
    *out_json = NULL;
    AVFormatContext *fmt = NULL;
    char text[256];
    int ret = avformat_open_input(&fmt, path, NULL, NULL);
    if (ret < 0) {
        set_err(err, errlen, "Not a readable media file (%s).", av_err(ret, text, sizeof(text)));
        return -1;
    }
    ret = avformat_find_stream_info(fmt, NULL);
    if (ret < 0) {
        avformat_close_input(&fmt);
        set_err(err, errlen, "The file's streams could not be read (%s).", av_err(ret, text, sizeof(text)));
        return -1;
    }
    Json j = {0};
    json_raw(&j, "{", 1);
    json_kv_str(&j, "format", fmt->iformat ? fmt->iformat->name : "");
    json_kv_str(&j, "format_long", fmt->iformat && fmt->iformat->long_name ? fmt->iformat->long_name : "");
    json_kv_num(&j, "duration", fmt->duration > 0 ? fmt->duration / (double)AV_TIME_BASE : 0.0);
    json_kv_num(&j, "start", fmt->start_time != AV_NOPTS_VALUE ? fmt->start_time / (double)AV_TIME_BASE : 0.0);
    json_kv_int(&j, "bit_rate", fmt->bit_rate);
    json_kv_int(&j, "chapters", fmt->nb_chapters);
    json_tags(&j, fmt->metadata);
    json_key(&j, "streams");
    json_raw(&j, "[", 1);
    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        AVCodecParameters *par = st->codecpar;
        json_raw(&j, "{", 1);
        json_kv_int(&j, "index", i);
        json_kv_str(&j, "type", av_get_media_type_string(par->codec_type) ? av_get_media_type_string(par->codec_type) : "unknown");
        json_kv_str(&j, "codec", avcodec_get_name(par->codec_id));
        const AVCodecDescriptor *desc = avcodec_descriptor_get(par->codec_id);
        json_kv_str(&j, "codec_long", desc && desc->long_name ? desc->long_name : "");
        const char *profile = avcodec_profile_name(par->codec_id, par->profile);
        json_kv_str(&j, "profile", profile ? profile : "");
        json_kv_int(&j, "bit_rate", par->bit_rate);
        json_kv_num(&j, "duration", st->duration > 0 ? st->duration * av_q2d(st->time_base) : 0.0);
        json_kv_int(&j, "default", (st->disposition & AV_DISPOSITION_DEFAULT) != 0);
        json_kv_int(&j, "forced", (st->disposition & AV_DISPOSITION_FORCED) != 0);
        json_kv_int(&j, "attached_pic", (st->disposition & AV_DISPOSITION_ATTACHED_PIC) != 0);
        if (par->codec_type == AVMEDIA_TYPE_VIDEO) {
            json_kv_int(&j, "width", par->width);
            json_kv_int(&j, "height", par->height);
            AVRational sar = par->sample_aspect_ratio;
            json_kv_num(&j, "sar", sar.num > 0 && sar.den > 0 ? av_q2d(sar) : 1.0);
            AVRational fr = av_guess_frame_rate(fmt, st, NULL);
            json_kv_num(&j, "fps", fr.num > 0 && fr.den > 0 ? av_q2d(fr) : 0.0);
            const AVPixFmtDescriptor *pix = av_pix_fmt_desc_get((enum AVPixelFormat)par->format);
            json_kv_str(&j, "pix_fmt", pix ? pix->name : "");
            json_kv_int(&j, "bit_depth", pix ? pix->comp[0].depth : 8);
            json_kv_str(&j, "color_transfer", av_color_transfer_name(par->color_trc) ? av_color_transfer_name(par->color_trc) : "");
            json_kv_str(&j, "color_primaries", av_color_primaries_name(par->color_primaries) ? av_color_primaries_name(par->color_primaries) : "");
            json_kv_str(&j, "color_space", av_color_space_name(par->color_space) ? av_color_space_name(par->color_space) : "");
            json_kv_str(&j, "field_order", par->field_order == AV_FIELD_PROGRESSIVE ? "progressive"
                                           : par->field_order == AV_FIELD_UNKNOWN   ? "unknown"
                                                                                    : "interlaced");
            double rotation = 0.0;
            const AVPacketSideData *sd = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
            if (sd && sd->size >= 9 * sizeof(int32_t)) rotation = av_display_rotation_get((const int32_t *)sd->data);
            json_kv_num(&j, "rotation", rotation);
            json_kv_int(&j, "frames", st->nb_frames);
        } else if (par->codec_type == AVMEDIA_TYPE_AUDIO) {
            json_kv_int(&j, "sample_rate", par->sample_rate);
            json_kv_int(&j, "channels", par->ch_layout.nb_channels);
            char layout[64] = "";
            av_channel_layout_describe(&par->ch_layout, layout, sizeof(layout));
            json_kv_str(&j, "layout", layout);
            const char *fmt_name = av_get_sample_fmt_name((enum AVSampleFormat)par->format);
            json_kv_str(&j, "sample_fmt", fmt_name ? fmt_name : "");
            json_kv_int(&j, "bits", par->bits_per_raw_sample ? par->bits_per_raw_sample : av_get_bytes_per_sample((enum AVSampleFormat)par->format) * 8);
        }
        const AVDictionaryEntry *lang = av_dict_get(st->metadata, "language", NULL, 0);
        json_kv_str(&j, "language", lang ? lang->value : "");
        const AVDictionaryEntry *title = av_dict_get(st->metadata, "title", NULL, 0);
        json_kv_str(&j, "title", title ? title->value : "");
        json_close(&j, '}');
    }
    json_close(&j, ']');
    if (j.size && j.data[j.size - 1] == ',') j.size--;
    json_raw(&j, "}", 1);
    avformat_close_input(&fmt);
    if (j.failed) {
        free(j.data);
        set_err(err, errlen, "Out of memory.");
        return -1;
    }
    *out_json = j.data;
    return 0;
}

/* --------------------------------------------------------------------------------------------- audio transcode */

typedef struct Transcode {
    AVFormatContext *in;
    AVFormatContext *out;
    AVCodecContext *dec;
    AVCodecContext *enc;
    AVFilterGraph *graph;
    AVFilterContext *src;
    AVFilterContext *sink;
    AVPacket *packet;
    AVFrame *frame;
    AVFrame *filtered;
    int in_index;
    int out_index;
    int64_t next_pts;
    int opened_io;
    int wrote_header;
    double gain_db;
    int soxr;
    char *err;
    size_t errlen;
} Transcode;

static void transcode_free(Transcode *t) {
    av_frame_free(&t->frame);
    av_frame_free(&t->filtered);
    av_packet_free(&t->packet);
    avfilter_graph_free(&t->graph);
    avcodec_free_context(&t->dec);
    avcodec_free_context(&t->enc);
    if (t->out) {
        if (t->opened_io) avio_closep(&t->out->pb);
        avformat_free_context(t->out);
        t->out = NULL;
    }
    avformat_close_input(&t->in);
}

/* The encoder's supported values (FFmpeg 7.1+ API). */
static const void *supported(const AVCodecContext *enc, enum AVCodecConfig what, int *count) {
    const void *values = NULL;
    *count = 0;
    if (avcodec_get_supported_config(enc, NULL, what, 0, &values, count) < 0) return NULL;
    return values;
}

static int pick_sample_rate(const AVCodecContext *enc, int wanted) {
    int count = 0;
    const int *rates = (const int *)supported(enc, AV_CODEC_CONFIG_SAMPLE_RATE, &count);
    if (!rates || count == 0) return wanted;
    int best = rates[0];
    for (int i = 0; i < count; i++) {
        if (rates[i] == wanted) return wanted;
        /* the nearest rate at or above the wanted one, else the highest below it */
        if (rates[i] >= wanted && (best < wanted || rates[i] < best)) best = rates[i];
        else if (best < wanted && rates[i] > best) best = rates[i];
    }
    return best;
}

static enum AVSampleFormat pick_sample_fmt(const AVCodecContext *enc, enum AVSampleFormat decoded, int bits) {
    int count = 0;
    const enum AVSampleFormat *fmts = (const enum AVSampleFormat *)supported(enc, AV_CODEC_CONFIG_SAMPLE_FORMAT, &count);
    if (!fmts || count == 0) return decoded;
    enum AVSampleFormat want = decoded;
    if (bits == 16) want = AV_SAMPLE_FMT_S16;
    else if (bits == 24) want = AV_SAMPLE_FMT_S32;
    else if (bits == 32) want = AV_SAMPLE_FMT_FLT;
    enum AVSampleFormat packed = av_get_packed_sample_fmt(want), planar = av_get_planar_sample_fmt(want);
    for (int i = 0; i < count; i++)
        if (fmts[i] == want || fmts[i] == packed || fmts[i] == planar) return fmts[i];
    /* Nothing of that depth: the deepest the encoder takes. */
    enum AVSampleFormat best = fmts[0];
    for (int i = 1; i < count; i++)
        if (av_get_bytes_per_sample(fmts[i]) > av_get_bytes_per_sample(best)) best = fmts[i];
    return best;
}

static int pick_layout(const AVCodecContext *enc, const AVChannelLayout *in, int channels, AVChannelLayout *out) {
    AVChannelLayout wanted = {0};
    if (channels > 0) av_channel_layout_default(&wanted, channels);
    else if (in->order == AV_CHANNEL_ORDER_UNSPEC) av_channel_layout_default(&wanted, in->nb_channels);
    else av_channel_layout_copy(&wanted, in);
    int count = 0;
    const AVChannelLayout *layouts = (const AVChannelLayout *)supported(enc, AV_CODEC_CONFIG_CHANNEL_LAYOUT, &count);
    if (!layouts || count == 0) {
        int ret = av_channel_layout_copy(out, &wanted);
        av_channel_layout_uninit(&wanted);
        return ret;
    }
    for (int i = 0; i < count; i++) {
        if (!av_channel_layout_compare(&layouts[i], &wanted)) {
            av_channel_layout_uninit(&wanted);
            return av_channel_layout_copy(out, &layouts[i]);
        }
    }
    /* Not supported as is: the supported layout with the most channels not above the wanted count (a downmix). */
    const AVChannelLayout *best = NULL;
    for (int i = 0; i < count; i++) {
        if (layouts[i].nb_channels <= wanted.nb_channels && (!best || layouts[i].nb_channels > best->nb_channels)) best = &layouts[i];
    }
    if (!best) best = &layouts[0];
    av_channel_layout_uninit(&wanted);
    return av_channel_layout_copy(out, best);
}

/* Built from the first decoded frame: its real rate, format and layout (a stream's header can disagree). */
static int build_graph(Transcode *t, const AVFrame *first) {
    double gain_db = t->gain_db;
    int soxr = t->soxr;
    char *err = t->err;
    size_t errlen = t->errlen;
    char args[512], layout_in[128], layout_out[128], spec[1024], text[256];
    t->graph = avfilter_graph_alloc();
    if (!t->graph) return AVERROR(ENOMEM);
    t->graph->nb_threads = 1;
    AVChannelLayout in_layout = {0};
    if (first->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC || first->ch_layout.nb_channels == 0)
        av_channel_layout_default(&in_layout, first->ch_layout.nb_channels ? first->ch_layout.nb_channels : t->dec->ch_layout.nb_channels);
    else av_channel_layout_copy(&in_layout, &first->ch_layout);
    av_channel_layout_describe(&in_layout, layout_in, sizeof(layout_in));
    av_channel_layout_uninit(&in_layout);
    AVRational tb = t->in->streams[t->in_index]->time_base;
    snprintf(args, sizeof(args), "time_base=%d/%d:sample_rate=%d:sample_fmt=%s:channel_layout=%s", tb.num, tb.den, first->sample_rate,
             av_get_sample_fmt_name((enum AVSampleFormat)first->format), layout_in);
    int ret = avfilter_graph_create_filter(&t->src, avfilter_get_by_name("abuffer"), "in", args, NULL, t->graph);
    if (ret < 0) {
        set_err(err, errlen, "Audio filter: %s", av_err(ret, text, sizeof(text)));
        return ret;
    }
    ret = avfilter_graph_create_filter(&t->sink, avfilter_get_by_name("abuffersink"), "out", NULL, NULL, t->graph);
    if (ret < 0) return ret;

    av_channel_layout_describe(&t->enc->ch_layout, layout_out, sizeof(layout_out));
    char volume[64] = "";
    if (gain_db != 0.0) snprintf(volume, sizeof(volume), "volume=%.3fdB:precision=float,", gain_db);
    snprintf(spec, sizeof(spec), "%saresample=%d%s,aformat=sample_fmts=%s:sample_rates=%d:channel_layouts=%s", volume, t->enc->sample_rate,
             soxr ? ":resampler=soxr:precision=28" : "", av_get_sample_fmt_name(t->enc->sample_fmt), t->enc->sample_rate, layout_out);

    AVFilterInOut *outputs = avfilter_inout_alloc(), *inputs = avfilter_inout_alloc();
    if (!outputs || !inputs) {
        avfilter_inout_free(&outputs);
        avfilter_inout_free(&inputs);
        return AVERROR(ENOMEM);
    }
    outputs->name = av_strdup("in");
    outputs->filter_ctx = t->src;
    outputs->pad_idx = 0;
    outputs->next = NULL;
    inputs->name = av_strdup("out");
    inputs->filter_ctx = t->sink;
    inputs->pad_idx = 0;
    inputs->next = NULL;
    ret = avfilter_graph_parse_ptr(t->graph, spec, &inputs, &outputs, NULL);
    avfilter_inout_free(&outputs);
    avfilter_inout_free(&inputs);
    if (ret >= 0) ret = avfilter_graph_config(t->graph, NULL);
    if (ret < 0) {
        set_err(err, errlen, "Audio filter: %s", av_err(ret, text, sizeof(text)));
        return ret;
    }
    if (!(t->enc->codec->capabilities & AV_CODEC_CAP_VARIABLE_FRAME_SIZE) && t->enc->frame_size > 0)
        av_buffersink_set_frame_size(t->sink, (unsigned)t->enc->frame_size);
    return 0;
}

static int write_encoded(Transcode *t) {
    int ret;
    while ((ret = avcodec_receive_packet(t->enc, t->packet)) >= 0) {
        t->packet->stream_index = t->out_index;
        av_packet_rescale_ts(t->packet, t->enc->time_base, t->out->streams[t->out_index]->time_base);
        ret = av_interleaved_write_frame(t->out, t->packet);
        if (ret < 0) return ret;
    }
    return (ret == AVERROR(EAGAIN) || ret == AVERROR_EOF) ? 0 : ret;
}

static int encode_filtered(Transcode *t, int flush) {
    int ret;
    for (;;) {
        ret = av_buffersink_get_frame(t->sink, t->filtered);
        if (ret == AVERROR(EAGAIN)) return 0;
        if (ret == AVERROR_EOF) break;
        if (ret < 0) return ret;
        t->filtered->pts = t->next_pts;
        t->next_pts += t->filtered->nb_samples;
        ret = avcodec_send_frame(t->enc, t->filtered);
        av_frame_unref(t->filtered);
        if (ret < 0) return ret;
        if ((ret = write_encoded(t)) < 0) return ret;
    }
    if (flush) {
        ret = avcodec_send_frame(t->enc, NULL);
        if (ret < 0 && ret != AVERROR_EOF) return ret;
        return write_encoded(t);
    }
    return 0;
}

static int filter_decoded(Transcode *t) {
    int ret;
    while ((ret = avcodec_receive_frame(t->dec, t->frame)) >= 0) {
        if (!t->graph && (ret = build_graph(t, t->frame)) < 0) {
            av_frame_unref(t->frame);
            return ret;
        }
        ret = av_buffersrc_add_frame_flags(t->src, t->frame, 0);
        av_frame_unref(t->frame);
        if (ret < 0) return ret;
        if ((ret = encode_filtered(t, 0)) < 0) return ret;
    }
    return (ret == AVERROR(EAGAIN) || ret == AVERROR_EOF) ? 0 : ret;
}

static int muxer_supports_cover(const char *muxer) {
    return !strcmp(muxer, "mp3") || !strcmp(muxer, "ipod") || !strcmp(muxer, "mp4") || !strcmp(muxer, "mov") || !strcmp(muxer, "flac") ||
           !strcmp(muxer, "matroska");
}

/* Cover art: a copy of each attached picture stream. Written right after the header. */
static int add_covers(Transcode *t, AVStream **covers, int max) {
    int count = 0;
    for (unsigned i = 0; i < t->in->nb_streams && count < max; i++) {
        AVStream *st = t->in->streams[i];
        if (!(st->disposition & AV_DISPOSITION_ATTACHED_PIC) || st->attached_pic.size <= 0) continue;
        enum AVCodecID id = st->codecpar->codec_id;
        if (id != AV_CODEC_ID_MJPEG && id != AV_CODEC_ID_PNG) continue;
        AVStream *out = avformat_new_stream(t->out, NULL);
        if (!out) return AVERROR(ENOMEM);
        int ret = avcodec_parameters_copy(out->codecpar, st->codecpar);
        if (ret < 0) return ret;
        out->codecpar->codec_tag = 0;
        out->disposition = AV_DISPOSITION_ATTACHED_PIC;
        out->time_base = (AVRational){1, 90000};
        av_dict_copy(&out->metadata, st->metadata, 0);
        covers[count++] = st;
    }
    return count;
}

static int remux(Transcode *t, const CfAudioJob *job, CfProgressFn progress, void *ctx, char *err, size_t errlen);

int cf_audio_transcode(const CfAudioJob *job, CfProgressFn progress, void *ctx, int *warnings, char *err, size_t errlen) {
    Transcode t;
    memset(&t, 0, sizeof(t));
    t.out_index = 0;
    char text[256];
    int invalid = 0, canceled = 0;
    if (warnings) *warnings = 0;

    AVDictionary *in_opts = NULL;
    int ret = avformat_open_input(&t.in, job->input, NULL, &in_opts);
    av_dict_free(&in_opts);
    if (ret < 0) {
        set_err(err, errlen, "Not a readable media file (%s).", av_err(ret, text, sizeof(text)));
        return -1;
    }
    if ((ret = avformat_find_stream_info(t.in, NULL)) < 0) {
        set_err(err, errlen, "The file's streams could not be read (%s).", av_err(ret, text, sizeof(text)));
        transcode_free(&t);
        return -1;
    }
    const AVCodec *decoder = NULL;
    t.in_index = av_find_best_stream(t.in, AVMEDIA_TYPE_AUDIO, -1, -1, &decoder, 0);
    if (t.in_index < 0 || !decoder) {
        set_err(err, errlen, t.in_index == AVERROR_DECODER_NOT_FOUND ? "No decoder for this audio format." : "The file has no audio.");
        transcode_free(&t);
        return -1;
    }
    AVStream *in_st = t.in->streams[t.in_index];
    for (unsigned i = 0; i < t.in->nb_streams; i++)
        if ((int)i != t.in_index && !(t.in->streams[i]->disposition & AV_DISPOSITION_ATTACHED_PIC)) t.in->streams[i]->discard = AVDISCARD_ALL;

    ret = avformat_alloc_output_context2(&t.out, NULL, job->muxer, job->output);
    if (ret < 0 || !t.out) {
        set_err(err, errlen, "The output format %s is not available.", job->muxer);
        transcode_free(&t);
        return -1;
    }
    if (job->copy_metadata) {
        av_dict_copy(&t.out->metadata, t.in->metadata, 0);
        static const char *drop[] = {"major_brand", "minor_version", "compatible_brands", "encoder", "iTunSMPB", "iTunNORM", "handler_name", "vendor_id", NULL};
        for (int i = 0; drop[i]; i++) av_dict_set(&t.out->metadata, drop[i], NULL, 0);
    }

    if (!strcmp(job->encoder, "copy")) {
        ret = remux(&t, job, progress, ctx, err, errlen);
        transcode_free(&t);
        return ret;
    }

    /* Decoder */
    t.dec = avcodec_alloc_context3(decoder);
    if (!t.dec || avcodec_parameters_to_context(t.dec, in_st->codecpar) < 0) {
        transcode_free(&t);
        return -1;
    }
    t.dec->pkt_timebase = in_st->time_base;
    /* One thread: audio frames are small, and frame threading (FLAC, ALAC, ...) costs more in hand-offs than it saves
       (measured: a FLAC re-encode took 15% longer with the decoder on 32 threads). */
    (void)job->threads;
    t.dec->thread_count = 1;
    if ((ret = avcodec_open2(t.dec, decoder, NULL)) < 0) {
        set_err(err, errlen, "The audio decoder could not start (%s).", av_err(ret, text, sizeof(text)));
        transcode_free(&t);
        return -1;
    }

    /* Encoder */
    const AVCodec *encoder = avcodec_find_encoder_by_name(job->encoder);
    if (!encoder) {
        set_err(err, errlen, "The %s encoder is not in this build.", job->encoder);
        transcode_free(&t);
        return -1;
    }
    int bits = job->bits;
    if (bits == 0 && (!strcmp(job->encoder, "flac") || !strcmp(job->encoder, "alac"))) {
        /* Keep the source's depth: 24-bit stays 24-bit, everything else 16. */
        int src_bits = in_st->codecpar->bits_per_raw_sample ? in_st->codecpar->bits_per_raw_sample : av_get_bytes_per_sample(t.dec->sample_fmt) * 8;
        bits = src_bits > 16 ? 24 : 16;
    }
    /* Some encoders do not list what they accept (libopus refuses "5.1(side)", WMA anything above stereo and 48 kHz):
     * when the first choice is refused, the standard layout for the channel count, then stereo at 48 kHz at most. */
    for (int attempt = 0; attempt < 3; attempt++) {
        avcodec_free_context(&t.enc);
        t.enc = avcodec_alloc_context3(encoder);
        if (!t.enc) {
            transcode_free(&t);
            return -1;
        }
        int rate = pick_sample_rate(t.enc, job->sample_rate > 0 ? job->sample_rate : t.dec->sample_rate);
        if (attempt == 0) {
            if ((ret = pick_layout(t.enc, &t.dec->ch_layout, job->channels, &t.enc->ch_layout)) < 0) {
                transcode_free(&t);
                return -1;
            }
        } else if (attempt == 1) {
            int n = job->channels > 0 ? job->channels : t.dec->ch_layout.nb_channels;
            av_channel_layout_default(&t.enc->ch_layout, n > 0 ? n : 2);
        } else {
            av_channel_layout_default(&t.enc->ch_layout, (job->channels == 1 || t.dec->ch_layout.nb_channels == 1) ? 1 : 2);
            if (rate > 48000) rate = pick_sample_rate(t.enc, 48000);
        }
        t.enc->sample_rate = rate;
        t.enc->sample_fmt = pick_sample_fmt(t.enc, t.dec->sample_fmt, bits);
        if (bits == 24 && (t.enc->sample_fmt == AV_SAMPLE_FMT_S32 || t.enc->sample_fmt == AV_SAMPLE_FMT_S32P)) t.enc->bits_per_raw_sample = 24;
        t.enc->time_base = (AVRational){1, t.enc->sample_rate};
        if (job->vbr_quality >= 0) {
            t.enc->flags |= AV_CODEC_FLAG_QSCALE;
            t.enc->global_quality = FF_QP2LAMBDA * job->vbr_quality;
        } else if (job->bit_rate > 0) {
            t.enc->bit_rate = job->bit_rate;
        }
        if (job->compression_level >= 0) t.enc->compression_level = job->compression_level;
        if (t.out->oformat->flags & AVFMT_GLOBALHEADER) t.enc->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
        AVDictionary *enc_opts = NULL;
        if (job->encoder_options && *job->encoder_options) av_dict_parse_string(&enc_opts, job->encoder_options, "=", ":", 0);
        ret = avcodec_open2(t.enc, encoder, &enc_opts);
        av_dict_free(&enc_opts);
        if (ret >= 0) break;
    }
    if (ret < 0) {
        set_err(err, errlen, "The %s encoder could not start with these settings (%s).", job->encoder, av_err(ret, text, sizeof(text)));
        transcode_free(&t);
        return -1;
    }

    /* Output streams */
    AVStream *out_st = avformat_new_stream(t.out, NULL);
    if (!out_st || avcodec_parameters_from_context(out_st->codecpar, t.enc) < 0) {
        transcode_free(&t);
        return -1;
    }
    out_st->time_base = t.enc->time_base;
    if (job->copy_metadata) av_dict_copy(&out_st->metadata, in_st->metadata, 0);
    av_dict_set(&out_st->metadata, "encoder", NULL, 0);
    AVStream *covers[4];
    int cover_count = 0;
    if (job->copy_cover && muxer_supports_cover(job->muxer)) cover_count = add_covers(&t, covers, 4);
    if (cover_count < 0) cover_count = 0;

    t.gain_db = job->gain_db;
    t.soxr = job->resampler_soxr;
    t.err = err;
    t.errlen = errlen;

    if (!(t.out->oformat->flags & AVFMT_NOFILE)) {
        if ((ret = avio_open(&t.out->pb, job->output, AVIO_FLAG_WRITE)) < 0) {
            set_err(err, errlen, "The output file could not be created (%s).", av_err(ret, text, sizeof(text)));
            transcode_free(&t);
            return -1;
        }
        t.opened_io = 1;
    }
    AVDictionary *mux_opts = NULL;
    if (job->muxer_options && *job->muxer_options) av_dict_parse_string(&mux_opts, job->muxer_options, "=", ":", 0);
    ret = avformat_write_header(t.out, &mux_opts);
    av_dict_free(&mux_opts);
    if (ret < 0) {
        set_err(err, errlen, "The output could not be started (%s).", av_err(ret, text, sizeof(text)));
        transcode_free(&t);
        return -1;
    }
    t.wrote_header = 1;
    for (int i = 0; i < cover_count; i++) {
        AVPacket *pic = av_packet_clone(&covers[i]->attached_pic);
        if (!pic) continue;
        pic->stream_index = 1 + i;
        pic->pts = pic->dts = 0;
        av_interleaved_write_frame(t.out, pic);
        av_packet_free(&pic);
    }

    t.packet = av_packet_alloc();
    t.frame = av_frame_alloc();
    t.filtered = av_frame_alloc();
    if (!t.packet || !t.frame || !t.filtered) {
        transcode_free(&t);
        return -1;
    }
    double duration = in_st->duration > 0 ? in_st->duration * av_q2d(in_st->time_base) : (t.in->duration > 0 ? t.in->duration / (double)AV_TIME_BASE : 0);
    double start = in_st->start_time != AV_NOPTS_VALUE ? in_st->start_time * av_q2d(in_st->time_base) : 0;
    int64_t reported = -1;
    AVPacket *read = av_packet_alloc();
    while (read && (ret = av_read_frame(t.in, read)) >= 0) {
        if (read->stream_index != t.in_index) {
            av_packet_unref(read);
            continue;
        }
        if (progress && duration > 0 && read->pts != AV_NOPTS_VALUE) {
            double at = read->pts * av_q2d(in_st->time_base) - start;
            int64_t permille = (int64_t)(at / duration * 1000.0);
            if (permille != reported) {
                reported = permille;
                if (progress(ctx, at / duration)) {
                    canceled = 1;
                    av_packet_unref(read);
                    break;
                }
            }
        } else if (progress && progress(ctx, -1.0)) {
            canceled = 1;
            av_packet_unref(read);
            break;
        }
        ret = avcodec_send_packet(t.dec, read);
        av_packet_unref(read);
        if (ret == AVERROR_INVALIDDATA) {
            invalid++;
            continue;
        }
        if (ret < 0 && ret != AVERROR(EAGAIN)) break;
        ret = filter_decoded(&t);
        if (ret == AVERROR_INVALIDDATA) {
            invalid++;
            ret = 0;
            continue;
        }
        if (ret < 0) break;
    }
    av_packet_free(&read);
    if (canceled) {
        transcode_free(&t);
        return 1;
    }
    if (ret == AVERROR_EOF || ret >= 0) {
        /* Flush: the decoder, the filters, then the encoder. */
        avcodec_send_packet(t.dec, NULL);
        ret = filter_decoded(&t);
        if (ret >= 0 && !t.graph) {
            set_err(err, errlen, invalid ? "The audio is damaged: nothing could be decoded." : "No audio could be decoded from this file.");
            transcode_free(&t);
            return -1;
        }
        if (ret >= 0) ret = av_buffersrc_add_frame_flags(t.src, NULL, 0);
        if (ret >= 0) ret = encode_filtered(&t, 1);
        if (ret >= 0) ret = av_write_trailer(t.out);
    }
    if (ret < 0) {
        set_err(err, errlen, "Conversion failed (%s).", av_err(ret, text, sizeof(text)));
        transcode_free(&t);
        return -1;
    }
    if (t.next_pts == 0) {
        set_err(err, errlen, "No audio could be decoded from this file.");
        transcode_free(&t);
        return -1;
    }
    if (warnings) *warnings = invalid;
    if (progress) progress(ctx, 1.0);
    transcode_free(&t);
    return 0;
}

/* Copies the audio packets into the new container without re-encoding (format change only). */
static int remux(Transcode *t, const CfAudioJob *job, CfProgressFn progress, void *ctx, char *err, size_t errlen) {
    char text[256];
    AVStream *in_st = t->in->streams[t->in_index];
    AVStream *out_st = avformat_new_stream(t->out, NULL);
    if (!out_st || avcodec_parameters_copy(out_st->codecpar, in_st->codecpar) < 0) return -1;
    out_st->codecpar->codec_tag = 0;
    out_st->time_base = in_st->time_base;
    if (job->copy_metadata) av_dict_copy(&out_st->metadata, in_st->metadata, 0);
    AVStream *covers[4];
    int cover_count = (job->copy_cover && muxer_supports_cover(job->muxer)) ? add_covers(t, covers, 4) : 0;
    if (cover_count < 0) cover_count = 0;
    int ret;
    if (!(t->out->oformat->flags & AVFMT_NOFILE)) {
        if ((ret = avio_open(&t->out->pb, job->output, AVIO_FLAG_WRITE)) < 0) {
            set_err(err, errlen, "The output file could not be created (%s).", av_err(ret, text, sizeof(text)));
            return -1;
        }
        t->opened_io = 1;
    }
    AVDictionary *mux_opts = NULL;
    if (job->muxer_options && *job->muxer_options) av_dict_parse_string(&mux_opts, job->muxer_options, "=", ":", 0);
    ret = avformat_write_header(t->out, &mux_opts);
    av_dict_free(&mux_opts);
    if (ret < 0) {
        set_err(err, errlen, "This audio cannot be copied into that format (%s).", av_err(ret, text, sizeof(text)));
        return -1;
    }
    for (int i = 0; i < cover_count; i++) {
        AVPacket *pic = av_packet_clone(&covers[i]->attached_pic);
        if (!pic) continue;
        pic->stream_index = 1 + i;
        pic->pts = pic->dts = 0;
        av_interleaved_write_frame(t->out, pic);
        av_packet_free(&pic);
    }
    double duration = in_st->duration > 0 ? in_st->duration * av_q2d(in_st->time_base) : (t->in->duration > 0 ? t->in->duration / (double)AV_TIME_BASE : 0);
    AVPacket *packet = av_packet_alloc();
    int canceled = 0;
    while (packet && (ret = av_read_frame(t->in, packet)) >= 0) {
        if (packet->stream_index != t->in_index) {
            av_packet_unref(packet);
            continue;
        }
        if (progress && duration > 0 && packet->pts != AV_NOPTS_VALUE && progress(ctx, packet->pts * av_q2d(in_st->time_base) / duration)) {
            canceled = 1;
            av_packet_unref(packet);
            break;
        }
        packet->stream_index = 0;
        av_packet_rescale_ts(packet, in_st->time_base, out_st->time_base);
        packet->pos = -1;
        ret = av_interleaved_write_frame(t->out, packet);
        av_packet_unref(packet);
        if (ret < 0) break;
    }
    av_packet_free(&packet);
    if (canceled) return 1;
    if (ret == AVERROR_EOF || ret >= 0) ret = av_write_trailer(t->out);
    if (ret < 0) {
        set_err(err, errlen, "Copying failed (%s).", av_err(ret, text, sizeof(text)));
        return -1;
    }
    if (progress) progress(ctx, 1.0);
    return 0;
}

/* ------------------------------------------------------------------------------------------------ loudness */

int cf_audio_measure(const char *input, int threads, CfProgressFn progress, void *ctx, double *lufs, double *true_peak, char *err, size_t errlen) {
    Transcode t;
    memset(&t, 0, sizeof(t));
    char text[256], args[512], layout[128];
    *lufs = 0;
    *true_peak = 0;
    int ret = avformat_open_input(&t.in, input, NULL, NULL);
    if (ret < 0 || avformat_find_stream_info(t.in, NULL) < 0) {
        set_err(err, errlen, "Not a readable media file.");
        transcode_free(&t);
        return -1;
    }
    const AVCodec *decoder = NULL;
    t.in_index = av_find_best_stream(t.in, AVMEDIA_TYPE_AUDIO, -1, -1, &decoder, 0);
    if (t.in_index < 0 || !decoder) {
        set_err(err, errlen, "The file has no audio.");
        transcode_free(&t);
        return -1;
    }
    AVStream *st = t.in->streams[t.in_index];
    for (unsigned i = 0; i < t.in->nb_streams; i++)
        if ((int)i != t.in_index) t.in->streams[i]->discard = AVDISCARD_ALL;
    t.dec = avcodec_alloc_context3(decoder);
    avcodec_parameters_to_context(t.dec, st->codecpar);
    t.dec->pkt_timebase = st->time_base;
    t.dec->thread_count = threads > 0 ? threads : 1;
    if (avcodec_open2(t.dec, decoder, NULL) < 0) {
        set_err(err, errlen, "The audio decoder could not start.");
        transcode_free(&t);
        return -1;
    }
    t.graph = avfilter_graph_alloc();
    t.graph->nb_threads = 1;
    AVChannelLayout in_layout = {0};
    if (t.dec->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC) av_channel_layout_default(&in_layout, t.dec->ch_layout.nb_channels);
    else av_channel_layout_copy(&in_layout, &t.dec->ch_layout);
    av_channel_layout_describe(&in_layout, layout, sizeof(layout));
    av_channel_layout_uninit(&in_layout);
    snprintf(args, sizeof(args), "time_base=%d/%d:sample_rate=%d:sample_fmt=%s:channel_layout=%s", st->time_base.num, st->time_base.den,
             t.dec->sample_rate, av_get_sample_fmt_name(t.dec->sample_fmt), layout);
    ret = avfilter_graph_create_filter(&t.src, avfilter_get_by_name("abuffer"), "in", args, NULL, t.graph);
    AVFilterContext *meter = NULL;
    if (ret >= 0) ret = avfilter_graph_create_filter(&meter, avfilter_get_by_name("ebur128"), "meter", "peak=true:framelog=quiet", NULL, t.graph);
    if (ret >= 0) ret = avfilter_graph_create_filter(&t.sink, avfilter_get_by_name("abuffersink"), "out", NULL, NULL, t.graph);
    if (ret >= 0) ret = avfilter_link(t.src, 0, meter, 0);
    if (ret >= 0) ret = avfilter_link(meter, 0, t.sink, 0);
    if (ret >= 0) ret = avfilter_graph_config(t.graph, NULL);
    if (ret < 0) {
        set_err(err, errlen, "Loudness meter: %s", av_err(ret, text, sizeof(text)));
        transcode_free(&t);
        return -1;
    }
    t.packet = av_packet_alloc();
    t.frame = av_frame_alloc();
    t.filtered = av_frame_alloc();
    double duration = st->duration > 0 ? st->duration * av_q2d(st->time_base) : (t.in->duration > 0 ? t.in->duration / (double)AV_TIME_BASE : 0);
    int canceled = 0;
    while ((ret = av_read_frame(t.in, t.packet)) >= 0) {
        if (t.packet->stream_index != t.in_index) {
            av_packet_unref(t.packet);
            continue;
        }
        if (progress && duration > 0 && t.packet->pts != AV_NOPTS_VALUE && progress(ctx, t.packet->pts * av_q2d(st->time_base) / duration)) {
            canceled = 1;
            av_packet_unref(t.packet);
            break;
        }
        ret = avcodec_send_packet(t.dec, t.packet);
        av_packet_unref(t.packet);
        if (ret < 0 && ret != AVERROR(EAGAIN) && ret != AVERROR_INVALIDDATA) break;
        while (avcodec_receive_frame(t.dec, t.frame) >= 0) {
            av_buffersrc_add_frame_flags(t.src, t.frame, 0);
            av_frame_unref(t.frame);
            while (av_buffersink_get_frame(t.sink, t.filtered) >= 0) av_frame_unref(t.filtered);
        }
    }
    if (!canceled) {
        avcodec_send_packet(t.dec, NULL);
        while (avcodec_receive_frame(t.dec, t.frame) >= 0) {
            av_buffersrc_add_frame_flags(t.src, t.frame, 0);
            av_frame_unref(t.frame);
        }
        av_buffersrc_add_frame_flags(t.src, NULL, 0);
        while (av_buffersink_get_frame(t.sink, t.filtered) >= 0) av_frame_unref(t.filtered);
        /* ebur128 publishes its summary as options on the filter instance. */
        double integrated = 0, peak = 0;
        if (av_opt_get_double(meter->priv, "integrated", 0, &integrated) < 0) integrated = 0;
        if (av_opt_get_double(meter->priv, "true_peak", 0, &peak) < 0) peak = 0;
        *lufs = integrated;
        *true_peak = peak;
    }
    transcode_free(&t);
    return canceled ? 1 : 0;
}

/* ---------------------------------------------------------------------------------------------- TIFF by FFmpeg */

/* Leaves in the first directory only the tags that say how the picture is stored: told to report damage, FFmpeg takes
 * every tag it does not know for some. */
static void tiff_needed_tags(uint8_t *tiff, size_t size) {
    static const uint16_t needed[] = {
        0x100, 0x101, 0x102, 0x103, 0x106, 0x10A, 0x111, 0x115, 0x116, 0x117, /* size, bits, compression, colors, strips */
        0x11C, 0x124, 0x125, 0x13D, 0x140, 0x142, 0x143, 0x144, 0x145, 0x212, /* planes, faxes, predictor, palette, tiles, chroma */
    };
    if (size < 8) return;
    int le = tiff[0] == 'I';
    size_t at = le ? AV_RL32(tiff + 4) : AV_RB32(tiff + 4);
    if (at > size - 2) return;
    uint8_t *entries = tiff + at + 2;
    unsigned count = le ? AV_RL16(tiff + at) : AV_RB16(tiff + at), left = 0;
    if ((size_t)count * 12 > size - at - 2) return;
    for (unsigned i = 0; i < count; i++) {
        unsigned tag = le ? AV_RL16(entries + 12 * i) : AV_RB16(entries + 12 * i);
        for (size_t k = 0; k < FF_ARRAY_ELEMS(needed); k++) {
            if (needed[k] != tag) continue;
            memmove(entries + 12 * left++, entries + 12 * i, 12);
            break;
        }
    }
    if (le) AV_WL16(tiff + at, left);
    else AV_WB16(tiff + at, left);
}

int cf_tiff_decode(const uint8_t *data, size_t size, int threads, CfImage *out, char *err, size_t errlen) {
    (void)threads;
    memset(out, 0, sizeof(*out));
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_TIFF);
    AVCodecContext *dec = codec ? avcodec_alloc_context3(codec) : NULL;
    AVPacket *packet = av_packet_alloc();
    AVFrame *frame = av_frame_alloc(), *plain = av_frame_alloc();
    struct SwsContext *sws = sws_alloc_context();
    int rc = -1;
    set_err(err, errlen, "TIFF: the picture is damaged, or of a kind that is not supported.");
    if (!dec || !packet || !frame || !plain || !sws || size > INT32_MAX - AV_INPUT_BUFFER_PADDING_SIZE) goto done;
    dec->max_pixels = 1000000000; /* MAX_PIXELS in cf-core's image module */
    dec->err_recognition = AV_EF_EXPLODE; /* or what does not decode is left black */
    if (avcodec_open2(dec, codec, NULL) < 0 || av_new_packet(packet, (int)size) < 0) goto done;
    memcpy(packet->data, data, size);
    tiff_needed_tags(packet->data, size);
    if (avcodec_send_packet(dec, packet) < 0) goto done;
    avcodec_send_packet(dec, NULL);
    if (avcodec_receive_frame(dec, frame) < 0) goto done;
    const AVPixFmtDescriptor *format = av_pix_fmt_desc_get(frame->format);
    if (!format) goto done;
    int palette = (format->flags & AV_PIX_FMT_FLAG_PAL) != 0;
    int alpha = !palette && (format->flags & AV_PIX_FMT_FLAG_ALPHA), gray = !palette && format->nb_components <= 2;
    if (!gray && !palette && !(format->flags & AV_PIX_FMT_FLAG_RGB)) { /* TIFF's YCbCr is JPEG's, unless it says otherwise */
        frame->color_range = AVCOL_RANGE_JPEG;
        frame->colorspace = AVCOL_SPC_SMPTE170M;
    }
    out->channels = alpha ? 4 : gray ? 1 : 3;
    plain->format = alpha ? AV_PIX_FMT_RGBA : gray ? AV_PIX_FMT_GRAY8 : AV_PIX_FMT_RGB24;
    plain->width = frame->width;
    plain->height = frame->height;
    plain->color_range = AVCOL_RANGE_JPEG;
    sws->flags = SWS_BICUBIC | SWS_ACCURATE_RND | SWS_FULL_CHR_H_INT;
    if (av_frame_get_buffer(plain, 0) < 0 || sws_scale_frame(sws, plain, frame) < 0) goto done;
    size_t row = (size_t)plain->width * out->channels;
    out->pixels_size = row * (size_t)plain->height;
    out->pixels = cf_rust_alloc(out->pixels_size);
    if (!out->pixels) goto done;
    for (int y = 0; y < plain->height; y++) memcpy(out->pixels + row * (size_t)y, plain->data[0] + (ptrdiff_t)plain->linesize[0] * y, row);
    out->width = (uint32_t)plain->width;
    out->height = (uint32_t)plain->height;
    out->orientation = 1;
    rc = 0;
done:
    if (rc != 0) cf_image_free(out);
    sws_free_context(&sws);
    av_frame_free(&frame);
    av_frame_free(&plain);
    av_packet_free(&packet);
    avcodec_free_context(&dec);
    return rc;
}

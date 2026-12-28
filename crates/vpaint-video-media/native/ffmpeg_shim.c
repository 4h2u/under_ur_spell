#include "ffmpeg_shim.h"

#include <errno.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libavutil/buffer.h>
#include <libavutil/error.h>
#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/mathematics.h>
#include <libavutil/pixfmt.h>
#include <libavutil/version.h>

#ifdef VPAINT_LIBVA_NATIVE
#include <libavutil/hwcontext_vaapi.h>
#include <unistd.h>
#include <va/va.h>
#include <va/va_drmcommon.h>
#endif

struct VpFfmpegCtx {
    AVFormatContext* format_ctx;
    AVCodecContext* codec_ctx;
    AVPacket* packet;
    AVFrame* frame;
    AVBufferRef* hw_device_ctx;
    int video_stream_index;
    int audio_stream_index;
    AVRational video_time_base;
    int eof_reached;
};

static void vp_set_err(char* err, size_t err_len, const char* fmt, ...) {
    va_list ap;
    if (!err || err_len == 0) {
        return;
    }
    va_start(ap, fmt);
    vsnprintf(err, err_len, fmt, ap);
    va_end(ap);
    err[err_len - 1] = '\0';
}

static int64_t vp_rescale_to_us(int64_t val, AVRational tb) {
    AVRational us_tb = { 1, 1000000 };
    if (val == AV_NOPTS_VALUE || tb.num <= 0 || tb.den <= 0) {
        return 0;
    }
    return av_rescale_q(val, tb, us_tb);
}

static int64_t vp_rescale_from_us(int64_t us, AVRational tb) {
    AVRational us_tb = { 1, 1000000 };
    if (tb.num <= 0 || tb.den <= 0) {
        return us;
    }
    return av_rescale_q(us, us_tb, tb);
}

static int32_t vp_map_color_space(enum AVColorSpace spc) {
    switch (spc) {
        case AVCOL_SPC_BT470BG:
        case AVCOL_SPC_SMPTE170M:
            return VP_COLOR_SPACE_REC601;
        case AVCOL_SPC_BT2020_NCL:
        case AVCOL_SPC_BT2020_CL:
            return VP_COLOR_SPACE_REC2020;
        default:
            return VP_COLOR_SPACE_REC709;
    }
}

static int32_t vp_map_color_range(enum AVColorRange range) {
    if (range == AVCOL_RANGE_JPEG) {
        return VP_COLOR_RANGE_FULL;
    }
    return VP_COLOR_RANGE_LIMITED;
}

static int32_t vp_map_pixel_format(int av_fmt) {
    switch (av_fmt) {
        case AV_PIX_FMT_NV12:
        case AV_PIX_FMT_VAAPI:
            return VP_PIX_FMT_NV12;
        case AV_PIX_FMT_YUV420P:
        default:
            return VP_PIX_FMT_YUV420P;
    }
}

static int vp_frame_is_keyframe(const AVFrame* frame) {
#if LIBAVUTIL_VERSION_MAJOR >= 59
    return (frame->flags & AV_FRAME_FLAG_KEY) != 0;
#else
    return frame->key_frame != 0;
#endif
}

static int64_t vp_frame_duration_raw(const AVFrame* frame) {
#if LIBAVUTIL_VERSION_MAJOR >= 58
    return frame->duration;
#else
    return frame->pkt_duration;
#endif
}

static uint16_t vp_audio_channels(const AVCodecParameters* par) {
    int nb_channels;
#if LIBAVUTIL_VERSION_MAJOR >= 58 || (LIBAVUTIL_VERSION_MAJOR == 57 && LIBAVUTIL_VERSION_MINOR >= 24)
    nb_channels = par->ch_layout.nb_channels;
#else
    nb_channels = par->channels;
#endif
    if (nb_channels < 0) {
        return 0;
    }
    if (nb_channels > 65535) {
        return 65535;
    }
    return (uint16_t)nb_channels;
}

#ifdef VPAINT_LIBVA_NATIVE
static enum AVPixelFormat vp_ff_get_vaapi_format(
    AVCodecContext* avctx,
    const enum AVPixelFormat* pix_fmts
) {
    const enum AVPixelFormat* p;
    (void)avctx;
    if (!pix_fmts) {
        return AV_PIX_FMT_NONE;
    }
    for (p = pix_fmts; *p != AV_PIX_FMT_NONE; ++p) {
        if (*p == AV_PIX_FMT_VAAPI) {
            return AV_PIX_FMT_VAAPI;
        }
    }
    return pix_fmts[0];
}

static void vp_close_prime_fds(const VADRMPRIMESurfaceDescriptor* desc, int keep_fd) {
    uint32_t i;
    uint32_t j;
    for (i = 0; i < desc->num_objects && i < 4; ++i) {
        int fd = desc->objects[i].fd;
        int already_closed = 0;
        if (fd < 0 || fd == keep_fd) {
            continue;
        }
        for (j = 0; j < i; ++j) {
            if (desc->objects[j].fd == fd) {
                already_closed = 1;
                break;
            }
        }
        if (!already_closed) {
            close(fd);
        }
    }
}

static int vp_export_vaapi_frame(
    const VpFfmpegCtx* ctx,
    const AVFrame* frame,
    VpDmaBufInfo* out_dmabuf,
    char* err,
    size_t err_len
) {
    AVHWDeviceContext* hw_dev;
    AVVAAPIDeviceContext* va_hw;
    VASurfaceID surface_id;
    VADRMPRIMESurfaceDescriptor desc;
    VAStatus st;
    int primary_fd = -1;
    uint64_t primary_modifier = 0;
    uint32_t plane_count = 0;
    uint32_t layer_idx;
    uint32_t plane_idx;

    if (!ctx->hw_device_ctx || !ctx->hw_device_ctx->data) {
        vp_set_err(err, err_len, "VA-API hw_device_ctx is null");
        return -1;
    }
    hw_dev = (AVHWDeviceContext*)ctx->hw_device_ctx->data;
    if (!hw_dev->hwctx) {
        vp_set_err(err, err_len, "AVHWDeviceContext.hwctx is null");
        return -1;
    }
    va_hw = (AVVAAPIDeviceContext*)hw_dev->hwctx;
    if (!va_hw->display) {
        vp_set_err(err, err_len, "AVVAAPIDeviceContext.display is null");
        return -1;
    }

    surface_id = (VASurfaceID)(uintptr_t)frame->data[3];
    memset(&desc, 0, sizeof(desc));
    st = vaExportSurfaceHandle(
        va_hw->display,
        surface_id,
        VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2,
        VA_EXPORT_SURFACE_READ_ONLY | VA_EXPORT_SURFACE_SEPARATE_LAYERS,
        &desc
    );
    if (st != VA_STATUS_SUCCESS) {
        vp_set_err(err, err_len, "vaExportSurfaceHandle failed (status %d)", (int)st);
        return -1;
    }

    if (desc.width == 0 || desc.height == 0 ||
        desc.num_objects == 0 || desc.num_objects > 4 ||
        desc.num_layers == 0 || desc.num_layers > 4) {
        vp_close_prime_fds(&desc, -1);
        vp_set_err(err, err_len, "invalid DRM_PRIME_2 descriptor geometry or counts");
        return -1;
    }

    memset(out_dmabuf, 0, sizeof(*out_dmabuf));

    for (layer_idx = 0; layer_idx < desc.num_layers; ++layer_idx) {
        uint32_t num_planes = desc.layers[layer_idx].num_planes;
        if (num_planes == 0 || num_planes > 4) {
            vp_close_prime_fds(&desc, -1);
            vp_set_err(err, err_len, "DRM_PRIME_2 layer %u has invalid plane count %u",
                       layer_idx, num_planes);
            return -1;
        }
        for (plane_idx = 0; plane_idx < num_planes; ++plane_idx) {
            uint32_t obj_idx = desc.layers[layer_idx].object_index[plane_idx];
            uint32_t offset = desc.layers[layer_idx].offset[plane_idx];
            uint32_t pitch = desc.layers[layer_idx].pitch[plane_idx];
            int fd;
            uint64_t mod;
            if (plane_count >= 4) {
                vp_close_prime_fds(&desc, -1);
                vp_set_err(err, err_len, "DRM_PRIME_2 total planes exceed 4");
                return -1;
            }
            if (obj_idx >= desc.num_objects) {
                vp_close_prime_fds(&desc, -1);
                vp_set_err(err, err_len, "DRM_PRIME_2 object index %u out of range", obj_idx);
                return -1;
            }
            fd = desc.objects[obj_idx].fd;
            mod = desc.objects[obj_idx].drm_format_modifier;
            if (fd < 0) {
                vp_close_prime_fds(&desc, -1);
                vp_set_err(err, err_len, "DRM_PRIME_2 object %u has negative fd %d", obj_idx, fd);
                return -1;
            }
            if (desc.objects[obj_idx].size > 0 && offset >= desc.objects[obj_idx].size) {
                vp_close_prime_fds(&desc, -1);
                vp_set_err(err, err_len, "DRM_PRIME_2 plane offset exceeds object size");
                return -1;
            }
            if (primary_fd < 0) {
                primary_fd = fd;
                primary_modifier = mod;
            } else if (fd != primary_fd) {
                vp_close_prime_fds(&desc, -1);
                vp_set_err(err, err_len, "DRM_PRIME_2 multi-fd surfaces are not supported");
                return -1;
            } else if (mod != primary_modifier) {
                vp_close_prime_fds(&desc, -1);
                vp_set_err(err, err_len, "DRM_PRIME_2 inconsistent format modifiers across planes");
                return -1;
            }

            out_dmabuf->plane_offsets[plane_count] = offset;
            out_dmabuf->plane_strides[plane_count] = pitch;
            plane_count++;
        }
    }

    if (primary_fd < 0 || plane_count == 0) {
        vp_close_prime_fds(&desc, -1);
        vp_set_err(err, err_len, "DRM_PRIME_2 descriptor contains no planes");
        return -1;
    }

    /* Close any unused extra object fds while keeping primary_fd alive for the caller. */
    vp_close_prime_fds(&desc, primary_fd);

    out_dmabuf->fd = primary_fd;
    out_dmabuf->width = desc.width;
    out_dmabuf->height = desc.height;
    out_dmabuf->drm_fourcc = (desc.fourcc != 0)
        ? desc.fourcc
        : (desc.num_layers == 1 ? desc.layers[0].drm_format : 0);
    out_dmabuf->modifier = primary_modifier;
    out_dmabuf->plane_count = (uint8_t)plane_count;
    return 0;
}
#endif /* VPAINT_LIBVA_NATIVE */

static int vp_copy_sw_planes(
    const AVFrame* frame,
    int32_t kind,
    VpDecodedFrame* out,
    char* err,
    size_t err_len
) {
    size_t plane_row_bytes[3];
    size_t plane_rows[3];
    size_t plane_count;
    size_t i;
    size_t row;
    uint32_t w = (uint32_t)frame->width;
    uint32_t h = (uint32_t)frame->height;

    if (w == 0 || h == 0 || (w & 1U) != 0 || (h & 1U) != 0) {
        vp_set_err(err, err_len, "planar YUV frame requires non-zero even dimensions (%ux%u)", w, h);
        return -1;
    }

    if (kind == VP_FRAME_KIND_SW_NV12) {
        plane_count = 2;
        plane_row_bytes[0] = (size_t)w;
        plane_rows[0] = (size_t)h;
        plane_row_bytes[1] = (size_t)w;
        plane_rows[1] = (size_t)(h / 2U);
        plane_row_bytes[2] = 0;
        plane_rows[2] = 0;
    } else {
        plane_count = 3;
        plane_row_bytes[0] = (size_t)w;
        plane_rows[0] = (size_t)h;
        plane_row_bytes[1] = (size_t)(w / 2U);
        plane_rows[1] = (size_t)(h / 2U);
        plane_row_bytes[2] = (size_t)(w / 2U);
        plane_rows[2] = (size_t)(h / 2U);
    }

    for (i = 0; i < plane_count; ++i) {
        const uint8_t* src = frame->data[i];
        int ls = frame->linesize[i];
        size_t row_bytes = plane_row_bytes[i];
        size_t rows = plane_rows[i];
        size_t stride;
        size_t total;
        uint8_t* dst;

        if (!src || ls <= 0) {
            vp_ff_free_frame(out);
            vp_set_err(err, err_len, "invalid software plane %zu (null=%d, linesize=%d)",
                       i, src == NULL ? 1 : 0, ls);
            return -1;
        }
        stride = (size_t)ls;
        if (stride < row_bytes) {
            vp_ff_free_frame(out);
            vp_set_err(err, err_len, "plane %zu linesize %zu smaller than row width %zu",
                       i, stride, row_bytes);
            return -1;
        }
        if (rows > 0 && row_bytes > SIZE_MAX / rows) {
            vp_ff_free_frame(out);
            vp_set_err(err, err_len, "plane %zu allocation size overflow", i);
            return -1;
        }
        total = row_bytes * rows;
        dst = (uint8_t*)malloc(total);
        if (!dst) {
            vp_ff_free_frame(out);
            vp_set_err(err, err_len, "out of memory allocating plane %zu (%zu bytes)", i, total);
            return -1;
        }
        for (row = 0; row < rows; ++row) {
            memcpy(dst + row * row_bytes, src + row * stride, row_bytes);
        }
        out->planes[i] = dst;
        out->plane_strides[i] = (uint32_t)row_bytes;
        out->plane_heights[i] = (uint32_t)rows;
    }

    out->kind = kind;
    return 0;
}

int vp_ff_open(const char* path, int try_vaapi, VpFfmpegCtx** out, char* err, size_t err_len) {
    VpFfmpegCtx* ctx;
    const AVCodec* decoder = NULL;
    AVStream* video_stream;
    int rc;
    int video_idx;
    int audio_idx;

    if (!path || !out) {
        vp_set_err(err, err_len, "invalid null argument to vp_ff_open");
        return -1;
    }
    *out = NULL;

    ctx = (VpFfmpegCtx*)calloc(1, sizeof(*ctx));
    if (!ctx) {
        vp_set_err(err, err_len, "out of memory allocating VpFfmpegCtx");
        return -1;
    }
    ctx->video_stream_index = -1;
    ctx->audio_stream_index = -1;
    ctx->video_time_base.num = 1;
    ctx->video_time_base.den = 1000;

    rc = avformat_open_input(&ctx->format_ctx, path, NULL, NULL);
    if (rc < 0 || !ctx->format_ctx) {
        vp_set_err(err, err_len, "avformat_open_input failed (code %d)", rc);
        vp_ff_close(ctx);
        return -1;
    }

    rc = avformat_find_stream_info(ctx->format_ctx, NULL);
    if (rc < 0) {
        vp_set_err(err, err_len, "avformat_find_stream_info failed (code %d)", rc);
        vp_ff_close(ctx);
        return -1;
    }

    audio_idx = av_find_best_stream(ctx->format_ctx, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    if (audio_idx >= 0) {
        ctx->audio_stream_index = audio_idx;
    }

    video_idx = av_find_best_stream(ctx->format_ctx, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (video_idx < 0) {
        vp_set_err(err, err_len, "no video stream found (code %d)", video_idx);
        vp_ff_close(ctx);
        return -1;
    }
    ctx->video_stream_index = video_idx;
    video_stream = ctx->format_ctx->streams[video_idx];
    ctx->video_time_base = video_stream->time_base;

    decoder = avcodec_find_decoder(video_stream->codecpar->codec_id);
    if (!decoder) {
        vp_set_err(err, err_len, "no decoder found for codec_id %d",
                   (int)video_stream->codecpar->codec_id);
        vp_ff_close(ctx);
        return -1;
    }

    ctx->codec_ctx = avcodec_alloc_context3(decoder);
    if (!ctx->codec_ctx) {
        vp_set_err(err, err_len, "avcodec_alloc_context3 returned null");
        vp_ff_close(ctx);
        return -1;
    }

    rc = avcodec_parameters_to_context(ctx->codec_ctx, video_stream->codecpar);
    if (rc < 0) {
        vp_set_err(err, err_len, "avcodec_parameters_to_context failed (code %d)", rc);
        vp_ff_close(ctx);
        return -1;
    }

#ifdef VPAINT_LIBVA_NATIVE
    if (try_vaapi) {
        AVBufferRef* hw_ref = NULL;
        if (av_hwdevice_ctx_create(&hw_ref, AV_HWDEVICE_TYPE_VAAPI, NULL, NULL, 0) >= 0 && hw_ref) {
            AVBufferRef* codec_hw_ref = av_buffer_ref(hw_ref);
            if (codec_hw_ref) {
                ctx->hw_device_ctx = hw_ref;
                ctx->codec_ctx->hw_device_ctx = codec_hw_ref;
                ctx->codec_ctx->get_format = vp_ff_get_vaapi_format;
            } else {
                av_buffer_unref(&hw_ref);
            }
        }
    }
#else
    (void)try_vaapi;
#endif

    rc = avcodec_open2(ctx->codec_ctx, decoder, NULL);
    if (rc < 0) {
        vp_set_err(err, err_len, "avcodec_open2 failed (code %d)", rc);
        vp_ff_close(ctx);
        return -1;
    }

    ctx->packet = av_packet_alloc();
    ctx->frame = av_frame_alloc();
    if (!ctx->packet || !ctx->frame) {
        vp_set_err(err, err_len, "failed to allocate AVPacket/AVFrame");
        vp_ff_close(ctx);
        return -1;
    }

    *out = ctx;
    return 0;
}

int vp_ff_probe(const VpFfmpegCtx* ctx, VpProbeInfo* out) {
    AVRational us_tb = { 1, 1000000 };
    int64_t duration_us = 0;

    if (!ctx || !ctx->format_ctx || !out) {
        return -1;
    }
    memset(out, 0, sizeof(*out));
    out->fps_num = 30;
    out->fps_den = 1;
    out->pixel_format = VP_PIX_FMT_YUV420P;
    out->color_space = VP_COLOR_SPACE_REC709;
    out->has_vaapi = ctx->hw_device_ctx != NULL ? 1 : 0;

    if (ctx->format_ctx->duration != AV_NOPTS_VALUE && ctx->format_ctx->duration > 0) {
        AVRational fmt_tb = { 1, AV_TIME_BASE };
        duration_us = av_rescale_q(ctx->format_ctx->duration, fmt_tb, us_tb);
    }

    if (ctx->video_stream_index >= 0 &&
        (unsigned int)ctx->video_stream_index < ctx->format_ctx->nb_streams) {
        const AVStream* st = ctx->format_ctx->streams[ctx->video_stream_index];
        const AVCodecParameters* par = st->codecpar;
        const char* cname = avcodec_get_name(par->codec_id);
        AVRational fps = st->avg_frame_rate;

        if (fps.num <= 0 || fps.den <= 0) {
            fps = st->r_frame_rate;
        }
        if (fps.num > 0 && fps.den > 0) {
            out->fps_num = (uint32_t)fps.num;
            out->fps_den = (uint32_t)fps.den;
        }
        if (par->width > 0) {
            out->width = (uint32_t)par->width;
        }
        if (par->height > 0) {
            out->height = (uint32_t)par->height;
        }
        out->pixel_format = vp_map_pixel_format(par->format);
        out->color_space = vp_map_color_space(par->color_space);
        if (duration_us <= 0 && st->duration != AV_NOPTS_VALUE && st->duration > 0) {
            duration_us = vp_rescale_to_us(st->duration, st->time_base);
        }
        if (cname) {
            snprintf(out->codec_name, sizeof(out->codec_name), "%s", cname);
        }
    }

    if (ctx->audio_stream_index >= 0 &&
        (unsigned int)ctx->audio_stream_index < ctx->format_ctx->nb_streams) {
        const AVStream* st = ctx->format_ctx->streams[ctx->audio_stream_index];
        const AVCodecParameters* par = st->codecpar;
        if (par->sample_rate > 0) {
            out->sample_rate = (uint32_t)par->sample_rate;
        }
        out->channels = vp_audio_channels(par);
        if (duration_us <= 0 && st->duration != AV_NOPTS_VALUE && st->duration > 0) {
            duration_us = vp_rescale_to_us(st->duration, st->time_base);
        }
        if (out->codec_name[0] == '\0') {
            const char* cname = avcodec_get_name(par->codec_id);
            if (cname) {
                snprintf(out->codec_name, sizeof(out->codec_name), "%s", cname);
            }
        }
    }

    if (out->codec_name[0] == '\0') {
        snprintf(out->codec_name, sizeof(out->codec_name), "unknown");
    }
    out->duration_us = duration_us > 0 ? duration_us : 0;
    return 0;
}

int vp_ff_seek(VpFfmpegCtx* ctx, int64_t target_us) {
    int64_t stream_ts;
    int rc;

    if (!ctx || !ctx->format_ctx || !ctx->codec_ctx || ctx->video_stream_index < 0) {
        return -1;
    }
    if (target_us < 0) {
        return -1;
    }

    stream_ts = vp_rescale_from_us(target_us, ctx->video_time_base);
    rc = av_seek_frame(ctx->format_ctx, ctx->video_stream_index, stream_ts, AVSEEK_FLAG_BACKWARD);
    if (rc < 0) {
        return -1;
    }
    avcodec_flush_buffers(ctx->codec_ctx);
    ctx->eof_reached = 0;
    return 0;
}

int vp_ff_decode_next(VpFfmpegCtx* ctx, VpDecodedFrame* out, char* err, size_t err_len) {
    if (!ctx || !ctx->format_ctx || !ctx->codec_ctx || !ctx->packet || !ctx->frame || !out) {
        vp_set_err(err, err_len, "invalid decoder state or null output frame");
        return -1;
    }
    memset(out, 0, sizeof(*out));

    for (;;) {
        int recv_rc = avcodec_receive_frame(ctx->codec_ctx, ctx->frame);
        if (recv_rc == 0) {
            int64_t pts_raw = ctx->frame->pts != AV_NOPTS_VALUE
                ? ctx->frame->pts
                : ctx->frame->best_effort_timestamp;
            int64_t dur_raw = vp_frame_duration_raw(ctx->frame);
            int res = -1;

            if (ctx->frame->width <= 0 || ctx->frame->height <= 0) {
                vp_set_err(err, err_len, "decoded frame has invalid dimensions %dx%d",
                           ctx->frame->width, ctx->frame->height);
                av_frame_unref(ctx->frame);
                return -1;
            }

            out->width = (uint32_t)ctx->frame->width;
            out->height = (uint32_t)ctx->frame->height;
            out->pts_us = vp_rescale_to_us(pts_raw, ctx->video_time_base);
            out->duration_us = vp_rescale_to_us(dur_raw, ctx->video_time_base);
            out->color_space = vp_map_color_space(ctx->frame->colorspace);
            out->color_range = vp_map_color_range(ctx->frame->color_range);
            out->keyframe = vp_frame_is_keyframe(ctx->frame);

            if (ctx->frame->format == AV_PIX_FMT_VAAPI) {
#ifdef VPAINT_LIBVA_NATIVE
                res = vp_export_vaapi_frame(ctx, ctx->frame, &out->dmabuf, err, err_len);
                if (res == 0) {
                    out->kind = VP_FRAME_KIND_HW_DMABUF;
                }
#else
                vp_set_err(err, err_len,
                           "received VA-API frame but shim was built without libva headers");
                res = -1;
#endif
            } else if (ctx->frame->format == AV_PIX_FMT_NV12) {
                res = vp_copy_sw_planes(ctx->frame, VP_FRAME_KIND_SW_NV12, out, err, err_len);
            } else if (ctx->frame->format == AV_PIX_FMT_YUV420P) {
                res = vp_copy_sw_planes(ctx->frame, VP_FRAME_KIND_SW_YUV420P, out, err, err_len);
            } else {
                vp_set_err(err, err_len, "unsupported decoded pixel format %d", ctx->frame->format);
                res = -1;
            }

            av_frame_unref(ctx->frame);
            if (res != 0) {
                vp_ff_free_frame(out);
            }
            return res;
        }

        if (recv_rc == AVERROR_EOF) {
            out->kind = VP_FRAME_KIND_EMPTY;
            return 0;
        }
        if (recv_rc != AVERROR(EAGAIN)) {
            vp_set_err(err, err_len, "avcodec_receive_frame failed (code %d)", recv_rc);
            return -1;
        }

        if (ctx->eof_reached) {
            out->kind = VP_FRAME_KIND_EMPTY;
            return 0;
        }

        {
            int read_rc = av_read_frame(ctx->format_ctx, ctx->packet);
            if (read_rc == AVERROR_EOF) {
                int drain_rc;
                ctx->eof_reached = 1;
                drain_rc = avcodec_send_packet(ctx->codec_ctx, NULL);
                if (drain_rc < 0 && drain_rc != AVERROR_EOF && drain_rc != AVERROR(EAGAIN)) {
                    vp_set_err(err, err_len, "avcodec_send_packet drain failed (code %d)", drain_rc);
                    return -1;
                }
                continue;
            }
            if (read_rc < 0) {
                vp_set_err(err, err_len, "av_read_frame failed (code %d)", read_rc);
                return -1;
            }

            if (ctx->packet->stream_index != ctx->video_stream_index) {
                av_packet_unref(ctx->packet);
                continue;
            }

            {
                int send_rc = avcodec_send_packet(ctx->codec_ctx, ctx->packet);
                av_packet_unref(ctx->packet);
                if (send_rc < 0 && send_rc != AVERROR(EAGAIN)) {
                    vp_set_err(err, err_len, "avcodec_send_packet failed (code %d)", send_rc);
                    return -1;
                }
            }
        }
    }
}

void vp_ff_free_frame(VpDecodedFrame* frame) {
    int i;
    if (!frame) {
        return;
    }
    for (i = 0; i < 3; ++i) {
        if (frame->planes[i]) {
            free(frame->planes[i]);
            frame->planes[i] = NULL;
        }
        frame->plane_strides[i] = 0;
        frame->plane_heights[i] = 0;
    }
    frame->kind = VP_FRAME_KIND_EMPTY;
}

void vp_ff_close(VpFfmpegCtx* ctx) {
    if (!ctx) {
        return;
    }
    if (ctx->frame) {
        av_frame_free(&ctx->frame);
    }
    if (ctx->packet) {
        av_packet_free(&ctx->packet);
    }
    if (ctx->codec_ctx) {
        avcodec_free_context(&ctx->codec_ctx);
    }
    if (ctx->hw_device_ctx) {
        av_buffer_unref(&ctx->hw_device_ctx);
    }
    if (ctx->format_ctx) {
        avformat_close_input(&ctx->format_ctx);
    }
    free(ctx);
}

#ifndef VPAINT_FFMPEG_SHIM_H
#define VPAINT_FFMPEG_SHIM_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Pixel format identifiers matching vpaint-video-media::format::PixelFormat. */
#define VP_PIX_FMT_NV12 0
#define VP_PIX_FMT_YUV420P 1
#define VP_PIX_FMT_RGBA8 2
#define VP_PIX_FMT_RGBA16F 3

/* Color space identifiers matching vpaint-video-media::format::ColorSpace. */
#define VP_COLOR_SPACE_REC709 0
#define VP_COLOR_SPACE_REC601 1
#define VP_COLOR_SPACE_REC2020 2
#define VP_COLOR_SPACE_LINEAR_SRGB 3

/* Color range identifiers matching vpaint-video-media::format::ColorRange. */
#define VP_COLOR_RANGE_LIMITED 0
#define VP_COLOR_RANGE_FULL 1

/* VpDecodedFrame::kind values. */
#define VP_FRAME_KIND_EMPTY 0
#define VP_FRAME_KIND_SW_NV12 1
#define VP_FRAME_KIND_SW_YUV420P 2
#define VP_FRAME_KIND_HW_DMABUF 3

typedef struct VpFfmpegCtx VpFfmpegCtx;

typedef struct VpProbeInfo {
    uint32_t width;
    uint32_t height;
    int64_t duration_us;
    uint32_t fps_num;
    uint32_t fps_den;
    uint32_t sample_rate;
    uint16_t channels;
    int32_t pixel_format;
    int32_t color_space;
    char codec_name[64];
    int32_t has_vaapi;
} VpProbeInfo;

typedef struct VpDmaBufInfo {
    int32_t fd;
    uint32_t width;
    uint32_t height;
    uint32_t drm_fourcc;
    uint64_t modifier;
    uint32_t plane_offsets[4];
    uint32_t plane_strides[4];
    uint8_t plane_count;
} VpDmaBufInfo;

typedef struct VpDecodedFrame {
    int32_t kind;
    uint32_t width;
    uint32_t height;
    int64_t pts_us;
    int64_t duration_us;
    int32_t color_space;
    int32_t color_range;
    int32_t keyframe;
    VpDmaBufInfo dmabuf;
    uint8_t* planes[3];
    uint32_t plane_strides[3];
    uint32_t plane_heights[3];
} VpDecodedFrame;

int vp_ff_open(const char* path, int try_vaapi, VpFfmpegCtx** out, char* err, size_t err_len);
int vp_ff_probe(const VpFfmpegCtx* ctx, VpProbeInfo* out);
int vp_ff_seek(VpFfmpegCtx* ctx, int64_t target_us);
int vp_ff_decode_next(VpFfmpegCtx* ctx, VpDecodedFrame* out, char* err, size_t err_len);
void vp_ff_free_frame(VpDecodedFrame* frame);
void vp_ff_close(VpFfmpegCtx* ctx);

#ifdef __cplusplus
}
#endif

#endif /* VPAINT_FFMPEG_SHIM_H */

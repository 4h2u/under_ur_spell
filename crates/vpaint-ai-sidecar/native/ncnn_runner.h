#pragma once

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct VpNcnn VpNcnn;

int vp_ncnn_load(const char* library_path, char* err, size_t err_n);
int vp_ncnn_gpu_count(void);
const char* vp_ncnn_gpu_name(int index);
int vp_ncnn_open(
    const char* param_path,
    const char* bin_path,
    int use_vulkan,
    int threads,
    VpNcnn** out,
    char* err,
    size_t err_n);
void vp_ncnn_close(VpNcnn* net);
int vp_ncnn_run_u2net(
    VpNcnn* net,
    const float* input_nchw_320,
    float* output_320,
    char* err,
    size_t err_n);
int vp_ncnn_run_migan(
    VpNcnn* net,
    const float* image_nchw_512,
    const float* mask_512,
    float* output_nchw_512,
    char* err,
    size_t err_n);
int vp_ncnn_run_ddcolor(
    VpNcnn* net,
    const float* input_nchw_256,
    float* output_ab_256,
    char* err,
    size_t err_n);
int vp_ncnn_run_zhang2016(
    VpNcnn* net,
    const float* input_l_256,
    float* output_ab_256,
    char* err,
    size_t err_n);
int vp_ncnn_run_deoldify(
    VpNcnn* net,
    const float* input_nchw_256,
    float* output_rgb_256,
    char* err,
    size_t err_n);

#ifdef __cplusplus
}
#endif

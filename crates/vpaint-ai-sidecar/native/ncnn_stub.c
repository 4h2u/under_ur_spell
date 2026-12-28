#include "ncnn_runner.h"

#include <stdio.h>

int vp_ncnn_load(const char* library_path, char* err, size_t err_n) {
  (void)library_path;
  snprintf(err, err_n,
           "this build has no ncnn Vulkan runtime. Rebuild with --features ncnn and NCNN_ROOT.");
  return 3;
}

int vp_ncnn_gpu_count(void) { return 0; }

const char* vp_ncnn_gpu_name(int index) {
  (void)index;
  return "";
}

int vp_ncnn_open(const char* param_path, const char* bin_path, int use_vulkan, int threads,
                 VpNcnn** out, char* err, size_t err_n) {
  (void)param_path;
  (void)bin_path;
  (void)use_vulkan;
  (void)threads;
  if (out) *out = NULL;
  snprintf(err, err_n, "ncnn Vulkan runtime is not compiled in");
  return 3;
}

void vp_ncnn_close(VpNcnn* net) { (void)net; }

int vp_ncnn_run_u2net(VpNcnn* net, const float* input_nchw_320, float* output_320, char* err,
                      size_t err_n) {
  (void)net;
  (void)input_nchw_320;
  (void)output_320;
  snprintf(err, err_n, "ncnn Vulkan runtime is not compiled in");
  return 3;
}

int vp_ncnn_run_migan(VpNcnn* net, const float* image_nchw_512, const float* mask_512,
                      float* output_nchw_512, char* err, size_t err_n) {
  (void)net;
  (void)image_nchw_512;
  (void)mask_512;
  (void)output_nchw_512;
  snprintf(err, err_n, "ncnn Vulkan runtime is not compiled in");
  return 3;
}

int vp_ncnn_run_ddcolor(VpNcnn* net, const float* input_nchw_256, float* output_ab_256,
                        char* err, size_t err_n) {
  (void)net;
  (void)input_nchw_256;
  (void)output_ab_256;
  snprintf(err, err_n, "ncnn Vulkan runtime is not compiled in");
  return 3;
}

int vp_ncnn_run_zhang2016(VpNcnn* net, const float* input_l_256, float* output_ab_256,
                          char* err, size_t err_n) {
  (void)net;
  (void)input_l_256;
  (void)output_ab_256;
  snprintf(err, err_n, "ncnn Vulkan runtime is not compiled in");
  return 3;
}

int vp_ncnn_run_deoldify(VpNcnn* net, const float* input_nchw_256, float* output_rgb_256,
                         char* err, size_t err_n) {
  (void)net;
  (void)input_nchw_256;
  (void)output_rgb_256;
  snprintf(err, err_n, "ncnn Vulkan runtime is not compiled in");
  return 3;
}

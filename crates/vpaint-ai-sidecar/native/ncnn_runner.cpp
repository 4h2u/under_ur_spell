#include "ncnn_runner.h"

#include <ncnn/gpu.h>
#include <ncnn/net.h>

#include <cstdio>
#include <cstring>
#include <string>

struct VpNcnn {
  ncnn::Net net;
  bool use_vulkan;
};

static void set_err(char* err, size_t n, const char* msg) {
  if (err == nullptr || n == 0) {
    return;
  }
  std::snprintf(err, n, "%s", msg != nullptr ? msg : "ncnn error");
}

extern "C" {

int vp_ncnn_load(const char* library_path, char* err, size_t err_n) {
  (void)library_path;
  (void)err;
  (void)err_n;
  return 0;
}

int vp_ncnn_gpu_count(void) { return ncnn::get_gpu_count(); }

const char* vp_ncnn_gpu_name(int index) {
  if (index < 0 || index >= ncnn::get_gpu_count()) {
    return "";
  }
  return ncnn::get_gpu_info(index).device_name();
}

int vp_ncnn_open(
    const char* param_path,
    const char* bin_path,
    int use_vulkan,
    int threads,
    VpNcnn** out,
    char* err,
    size_t err_n) {
  if (out == nullptr) {
    set_err(err, err_n, "missing ncnn out pointer");
    return 2;
  }
  *out = nullptr;
  if (param_path == nullptr || param_path[0] == '\0' || bin_path == nullptr || bin_path[0] == '\0') {
    set_err(err, err_n, "ncnn param or bin path is empty");
    return 2;
  }
  if (use_vulkan && ncnn::get_gpu_count() <= 0) {
    set_err(err, err_n, "no Vulkan GPU device available for ncnn");
    return 3;
  }
  auto* ctx = new VpNcnn();
  ctx->use_vulkan = (use_vulkan != 0);
  ctx->net.opt.use_vulkan_compute = ctx->use_vulkan;
  ctx->net.opt.num_threads = threads > 0 ? threads : 4;
  if (ctx->use_vulkan) {
    ctx->net.set_vulkan_device(0);
  }
  if (ctx->net.load_param(param_path) != 0) {
    set_err(err, err_n, "ncnn failed to load param file");
    delete ctx;
    return 3;
  }
  if (ctx->net.load_model(bin_path) != 0) {
    set_err(err, err_n, "ncnn failed to load bin file");
    delete ctx;
    return 3;
  }
  *out = ctx;
  return 0;
}

void vp_ncnn_close(VpNcnn* net) {
  delete net;
}

int vp_ncnn_run_u2net(
    VpNcnn* net,
    const float* input_nchw_320,
    float* output_320,
    char* err,
    size_t err_n) {
  if (net == nullptr || input_nchw_320 == nullptr || output_320 == nullptr) {
    set_err(err, err_n, "invalid null argument to vp_ncnn_run_u2net");
    return 2;
  }
  ncnn::Mat in(320, 320, 3);
  const size_t plane = 320 * 320;
  for (int c = 0; c < 3; ++c) {
    std::memcpy(in.channel(c), input_nchw_320 + c * plane, plane * sizeof(float));
  }
  ncnn::Extractor ex = net->net.create_extractor();
  if (ex.input("in0", in) != 0) {
    set_err(err, err_n, "ncnn failed to bind input in0");
    return 3;
  }
  ncnn::Mat out;
  if (ex.extract("out0", out) != 0) {
    set_err(err, err_n, "ncnn failed to extract output out0");
    return 3;
  }
  if (out.w != 320 || out.h != 320 || out.c != 1) {
    std::snprintf(err, err_n, "unexpected u2net ncnn output shape %dx%dx%d", out.w, out.h, out.c);
    return 3;
  }
  std::memcpy(output_320, out.channel(0), plane * sizeof(float));
  return 0;
}

}  // extern "C"

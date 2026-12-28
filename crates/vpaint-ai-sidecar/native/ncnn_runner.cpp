#include "ncnn_runner.h"

#include <ncnn/gpu.h>
#include <ncnn/net.h>

#include <cstdio>
#include <cstring>
#include <string>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

static FILE* open_utf8_rb(const char* path) {
  if (path == nullptr || path[0] == '\0') {
    return nullptr;
  }
  int needed = MultiByteToWideChar(CP_UTF8, 0, path, -1, nullptr, 0);
  if (needed <= 0) {
    return nullptr;
  }
  std::wstring wpath(static_cast<size_t>(needed), L'\0');
  if (MultiByteToWideChar(CP_UTF8, 0, path, -1, wpath.data(), needed) <= 0) {
    return nullptr;
  }
  return _wfopen(wpath.c_str(), L"rb");
}
#endif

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
#ifdef _WIN32
  FILE* param_fp = open_utf8_rb(param_path);
  if (param_fp == nullptr) {
    set_err(err, err_n, "ncnn failed to open param file");
    delete ctx;
    return 3;
  }
  int param_rc = ctx->net.load_param(param_fp);
  std::fclose(param_fp);
  if (param_rc != 0) {
    set_err(err, err_n, "ncnn failed to load param file");
    delete ctx;
    return 3;
  }
  FILE* bin_fp = open_utf8_rb(bin_path);
  if (bin_fp == nullptr) {
    set_err(err, err_n, "ncnn failed to open bin file");
    delete ctx;
    return 3;
  }
  int bin_rc = ctx->net.load_model(bin_fp);
  std::fclose(bin_fp);
  if (bin_rc != 0) {
    set_err(err, err_n, "ncnn failed to load bin file");
    delete ctx;
    return 3;
  }
#else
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
#endif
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

int vp_ncnn_run_migan(
    VpNcnn* net,
    const float* image_nchw_512,
    const float* mask_512,
    float* output_nchw_512,
    char* err,
    size_t err_n) {
  if (net == nullptr || image_nchw_512 == nullptr || mask_512 == nullptr ||
      output_nchw_512 == nullptr) {
    set_err(err, err_n, "invalid null argument to vp_ncnn_run_migan");
    return 2;
  }
  const size_t plane = 512 * 512;
  ncnn::Mat in0(512, 512, 3);
  for (int c = 0; c < 3; ++c) {
    std::memcpy(in0.channel(c), image_nchw_512 + c * plane, plane * sizeof(float));
  }
  ncnn::Mat in1(512, 512, 1);
  std::memcpy(in1.channel(0), mask_512, plane * sizeof(float));

  ncnn::Extractor ex = net->net.create_extractor();
  if (ex.input("in0", in0) != 0) {
    set_err(err, err_n, "ncnn failed to bind input in0");
    return 3;
  }
  if (ex.input("in1", in1) != 0) {
    set_err(err, err_n, "ncnn failed to bind input in1");
    return 3;
  }
  ncnn::Mat out;
  if (ex.extract("out0", out) != 0) {
    set_err(err, err_n, "ncnn failed to extract output out0");
    return 3;
  }
  if (out.w != 512 || out.h != 512 || out.c != 3) {
    std::snprintf(err, err_n, "unexpected migan ncnn output shape %dx%dx%d", out.w, out.h, out.c);
    return 3;
  }
  for (int c = 0; c < 3; ++c) {
    std::memcpy(output_nchw_512 + c * plane, out.channel(c), plane * sizeof(float));
  }
  return 0;
}

int vp_ncnn_run_ddcolor(
    VpNcnn* net,
    const float* input_nchw_256,
    float* output_ab_256,
    char* err,
    size_t err_n) {
  if (net == nullptr || input_nchw_256 == nullptr || output_ab_256 == nullptr) {
    set_err(err, err_n, "invalid null argument to vp_ncnn_run_ddcolor");
    return 2;
  }
  const size_t plane = 256 * 256;
  ncnn::Mat in0(256, 256, 3);
  for (int c = 0; c < 3; ++c) {
    std::memcpy(in0.channel(c), input_nchw_256 + c * plane, plane * sizeof(float));
  }
  ncnn::Extractor ex = net->net.create_extractor();
  if (ex.input("in0", in0) != 0) {
    set_err(err, err_n, "ncnn failed to bind input in0");
    return 3;
  }
  ncnn::Mat out;
  if (ex.extract("out0", out) != 0) {
    set_err(err, err_n, "ncnn failed to extract output out0");
    return 3;
  }
  if (out.w != 256 || out.h != 256 || out.c != 2) {
    std::snprintf(err, err_n, "unexpected ddcolor ncnn output shape %dx%dx%d", out.w, out.h, out.c);
    return 3;
  }
  for (int c = 0; c < 2; ++c) {
    std::memcpy(output_ab_256 + c * plane, out.channel(c), plane * sizeof(float));
  }
  return 0;
}

int vp_ncnn_run_zhang2016(
    VpNcnn* net,
    const float* input_l_256,
    float* output_ab_256,
    char* err,
    size_t err_n) {
  if (net == nullptr || input_l_256 == nullptr || output_ab_256 == nullptr) {
    set_err(err, err_n, "invalid null argument to vp_ncnn_run_zhang2016");
    return 2;
  }
  const size_t plane = 256 * 256;
  ncnn::Mat in0(256, 256, 1);
  std::memcpy(in0.channel(0), input_l_256, plane * sizeof(float));
  ncnn::Extractor ex = net->net.create_extractor();
  if (ex.input("in0", in0) != 0) {
    set_err(err, err_n, "ncnn failed to bind input in0");
    return 3;
  }
  ncnn::Mat out;
  if (ex.extract("out0", out) != 0) {
    set_err(err, err_n, "ncnn failed to extract output out0");
    return 3;
  }
  if (out.w != 256 || out.h != 256 || out.c != 2) {
    std::snprintf(err, err_n, "unexpected zhang2016 ncnn output shape %dx%dx%d", out.w, out.h, out.c);
    return 3;
  }
  for (int c = 0; c < 2; ++c) {
    std::memcpy(output_ab_256 + c * plane, out.channel(c), plane * sizeof(float));
  }
  return 0;
}

int vp_ncnn_run_deoldify(
    VpNcnn* net,
    const float* input_nchw_256,
    float* output_rgb_256,
    char* err,
    size_t err_n) {
  if (net == nullptr || input_nchw_256 == nullptr || output_rgb_256 == nullptr) {
    set_err(err, err_n, "invalid null argument to vp_ncnn_run_deoldify");
    return 2;
  }
  const size_t plane = 256 * 256;
  ncnn::Mat in0(256, 256, 3);
  for (int c = 0; c < 3; ++c) {
    std::memcpy(in0.channel(c), input_nchw_256 + c * plane, plane * sizeof(float));
  }
  ncnn::Extractor ex = net->net.create_extractor();
  if (ex.input("in0", in0) != 0) {
    set_err(err, err_n, "ncnn failed to bind input in0");
    return 3;
  }
  ncnn::Mat out;
  if (ex.extract("out0", out) != 0) {
    set_err(err, err_n, "ncnn failed to extract output out0");
    return 3;
  }
  if (out.w != 256 || out.h != 256 || out.c != 3) {
    std::snprintf(err, err_n, "unexpected deoldify ncnn output shape %dx%dx%d", out.w, out.h, out.c);
    return 3;
  }
  for (int c = 0; c < 3; ++c) {
    std::memcpy(output_rgb_256 + c * plane, out.channel(c), plane * sizeof(float));
  }
  return 0;
}

}  // extern "C"

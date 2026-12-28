#include "ort_runner.h"

#include <stdio.h>
#include <string.h>

static void set_err(char* err, size_t n, const char* msg) {
  if (err != NULL && n > 0) {
    snprintf(err, n, "%s", msg);
  }
}

int vp_ort_load(const char* library_path, char* err, size_t err_n) {
  (void)library_path;
  set_err(err, err_n, "built without ONNX Runtime");
  return 3;
}

int vp_ort_open(const char* model_path, int threads, VpOrt** out, char* err, size_t err_n) {
  return vp_ort_open_with_device(model_path, threads, 0, out, err, err_n);
}

int vp_ort_open_with_device(const char* model_path, int threads, int prefer_gpu, VpOrt** out,
                            char* err, size_t err_n) {
  (void)model_path;
  (void)threads;
  (void)prefer_gpu;
  if (out != NULL) {
    *out = NULL;
  }
  set_err(err, err_n, "built without ONNX Runtime");
  return 3;
}

void vp_ort_close(VpOrt* session) { (void)session; }

const char* vp_ort_runtime_version(void) { return "absent"; }

const char* vp_ort_provider(void) { return "none"; }

int vp_ort_describe(VpOrt* session, char* buf, size_t n, char* err, size_t err_n) {
  (void)session;
  if (buf != NULL && n > 0) {
    buf[0] = '\0';
  }
  set_err(err, err_n, "built without ONNX Runtime");
  return 3;
}

int vp_ort_run(VpOrt* session, const VpTensorView* inputs, size_t n_in,
               const char* const* output_names, size_t n_out, VpTensorOut* outputs, char* err,
               size_t err_n) {
  (void)session;
  (void)inputs;
  (void)n_in;
  (void)output_names;
  (void)n_out;
  (void)outputs;
  set_err(err, err_n, "built without ONNX Runtime");
  return 3;
}

void vp_ort_free(void* ptr) { (void)ptr; }

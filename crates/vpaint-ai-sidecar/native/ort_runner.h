#ifndef VPAINT_ORT_RUNNER_H
#define VPAINT_ORT_RUNNER_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct VpOrt VpOrt;

typedef struct VpTensorView {
  const char* name;
  int32_t dtype; /* 1 = float32, 2 = uint8 */
  int32_t _pad;
  const int64_t* shape;
  size_t rank;
  const void* data;
  size_t nbytes;
} VpTensorView;

typedef struct VpTensorOut {
  char name[128];
  int32_t dtype;
  int32_t rank;
  int64_t shape[8];
  uint8_t* data;
  size_t nbytes;
} VpTensorOut;

/* 0 on success. Non-zero is an error code; err is a short UTF-8 message. */
/* dlopen an extracted libonnxruntime. Must be called before open/run. */
int vp_ort_load(const char* library_path, char* err, size_t err_n);
int vp_ort_open(const char* model_path, int threads, VpOrt** out, char* err, size_t err_n);
int vp_ort_open_with_device(const char* model_path, int threads, int prefer_gpu, VpOrt** out,
                            char* err, size_t err_n);
void vp_ort_close(VpOrt* session);
const char* vp_ort_runtime_version(void);
/* CPUExecutionProvider on Linux, or DmlExecutionProvider on Windows when DirectML is present. */
const char* vp_ort_provider(void);
int vp_ort_describe(VpOrt* session, char* buf, size_t n, char* err, size_t err_n);
int vp_ort_run(VpOrt* session, const VpTensorView* inputs, size_t n_in,
               const char* const* output_names, size_t n_out, VpTensorOut* outputs,
               char* err, size_t err_n);
void vp_ort_free(void* ptr);

#ifdef __cplusplus
}
#endif

#endif

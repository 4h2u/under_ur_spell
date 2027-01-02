#include "ort_runner.h"

#include <onnxruntime_c_api.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <dlfcn.h>
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if ORT_API_VERSION != 32
#error "vpaint-ai-sidecar expects ONNX Runtime C API 32 (1.32 headers)"
#endif

struct VpOrt {
  const OrtApi* api;
  OrtEnv* env;
  OrtSession* session;
  OrtAllocator* allocator;
};

static void set_err(char* err, size_t n, const char* msg) {
  if (err == NULL || n == 0) {
    return;
  }
  snprintf(err, n, "%s", msg != NULL ? msg : "onnxruntime error");
}

static int check(const OrtApi* api, OrtStatus* status, char* err, size_t n) {
  if (status == NULL) {
    return 0;
  }
  set_err(err, n, api->GetErrorMessage(status));
  api->ReleaseStatus(status);
  return 1;
}

#ifdef _WIN32
static wchar_t* utf8_to_wide(const char* src) {
  int len = MultiByteToWideChar(CP_UTF8, 0, src, -1, NULL, 0);
  wchar_t* wide;
  if (len <= 0) {
    return NULL;
  }
  wide = (wchar_t*)malloc((size_t)len * sizeof(wchar_t));
  if (wide == NULL) {
    return NULL;
  }
  if (MultiByteToWideChar(CP_UTF8, 0, src, -1, wide, len) <= 0) {
    free(wide);
    return NULL;
  }
  return wide;
}

static HMODULE library_handle = NULL;
#else
static void* library_handle = NULL;
#endif
static const OrtApiBase* (*ort_get_api_base)(void) = NULL;

int vp_ort_load(const char* library_path, char* err, size_t err_n) {
  if (library_path == NULL || library_path[0] == '\0') {
    set_err(err, err_n, "ONNX Runtime library path is empty");
    return 2;
  }
  if (ort_get_api_base != NULL) {
    return 0;
  }
#ifdef _WIN32
  {
    wchar_t* wide_path = utf8_to_wide(library_path);
    HMODULE handle;
    FARPROC proc;
    if (wide_path == NULL) {
      set_err(err, err_n, "failed to convert ONNX Runtime path to UTF-16");
      return 3;
    }
    handle = LoadLibraryW(wide_path);
    free(wide_path);
    if (handle == NULL) {
      char buf[128];
      snprintf(buf, sizeof(buf), "LoadLibraryW failed (Win32 error %lu)",
               (unsigned long)GetLastError());
      set_err(err, err_n, buf);
      return 3;
    }
    proc = GetProcAddress(handle, "OrtGetApiBase");
    if (proc == NULL) {
      set_err(err, err_n,
              "OrtGetApiBase is missing; this is not the CPU ONNX Runtime library");
      FreeLibrary(handle);
      return 3;
    }
    ort_get_api_base = (const OrtApiBase* (*)(void))(void*)proc;
    library_handle = handle;
  }
#else
  {
    void* handle = dlopen(library_path, RTLD_NOW | RTLD_LOCAL);
    if (handle == NULL) {
      set_err(err, err_n, dlerror());
      return 3;
    }
    ort_get_api_base = (const OrtApiBase* (*)(void))dlsym(handle, "OrtGetApiBase");
    if (ort_get_api_base == NULL) {
      set_err(err, err_n,
              "OrtGetApiBase is missing; this is not the CPU ONNX Runtime library");
      dlclose(handle);
      return 3;
    }
    library_handle = handle;
  }
#endif
  return 0;
}

const char* vp_ort_runtime_version(void) {
  const OrtApiBase* base;
  if (ort_get_api_base == NULL) {
    return "not-loaded";
  }
  base = ort_get_api_base();
  if (base == NULL || base->GetVersionString == NULL) {
    return "unknown";
  }
  return base->GetVersionString();
}

static int active_dml = 0;

const char* vp_ort_provider(void) {
  return active_dml ? "DmlExecutionProvider" : "CPUExecutionProvider";
}

void vp_ort_free(void* ptr) { free(ptr); }

int vp_ort_open(const char* model_path, int threads, VpOrt** out, char* err, size_t err_n) {
  return vp_ort_open_with_device(model_path, threads, 0, out, err, err_n);
}

int vp_ort_open_with_device(const char* model_path, int threads, int prefer_gpu, VpOrt** out,
                            char* err, size_t err_n) {
  const OrtApiBase* base;
  const OrtApi* api;
  OrtSessionOptions* options = NULL;
  VpOrt* session;
  int create_failed;
  active_dml = 0;
  if (out == NULL) {
    set_err(err, err_n, "missing session out pointer");
    return 2;
  }
  *out = NULL;
  if (model_path == NULL || model_path[0] == '\0') {
    set_err(err, err_n, "model path is empty");
    return 2;
  }
  if (ort_get_api_base == NULL) {
    set_err(err, err_n, "ONNX Runtime library is not loaded");
    return 3;
  }
  base = ort_get_api_base();
  if (base == NULL) {
    set_err(err, err_n, "OrtGetApiBase returned null");
    return 3;
  }
  api = base->GetApi(ORT_API_VERSION);
  if (api == NULL) {
    set_err(err, err_n, "installed ONNX Runtime rejected C API 32");
    return 3;
  }
  session = calloc(1, sizeof(*session));
  if (session == NULL) {
    set_err(err, err_n, "out of memory");
    return 3;
  }
  session->api = api;
  if (check(api, api->CreateEnv(ORT_LOGGING_LEVEL_ERROR, "vpaint-ai-sidecar", &session->env), err,
            err_n)) {
    free(session);
    return 3;
  }
  if (check(api, api->CreateSessionOptions(&options), err, err_n)) {
    api->ReleaseEnv(session->env);
    free(session);
    return 3;
  }
  if (threads < 1) {
    threads = 1;
  }
  if (threads > 64) {
    threads = 64;
  }
  create_failed =
      check(api, api->SetIntraOpNumThreads(options, threads), err, err_n) ||
      check(api, api->SetInterOpNumThreads(options, 1), err, err_n) ||
      check(api, api->SetSessionGraphOptimizationLevel(options, ORT_ENABLE_EXTENDED), err,
            err_n) ||
      check(api, api->SetSessionLogSeverityLevel(options, ORT_LOGGING_LEVEL_ERROR), err, err_n);
#ifdef _WIN32
  if (!create_failed && prefer_gpu && library_handle != NULL) {
    typedef OrtStatus* (*AppendDmlFn)(OrtSessionOptions*, int);
    FARPROC dml_proc =
        GetProcAddress(library_handle, "OrtSessionOptionsAppendExecutionProvider_DML");
    if (dml_proc != NULL) {
      AppendDmlFn append_dml = (AppendDmlFn)(void*)dml_proc;
      OrtStatus* mem_st = api->DisableMemPattern(options);
      if (mem_st != NULL) {
        api->ReleaseStatus(mem_st);
      }
      OrtStatus* mode_st = api->SetSessionExecutionMode(options, ORT_SEQUENTIAL);
      if (mode_st != NULL) {
        api->ReleaseStatus(mode_st);
      }
      OrtStatus* dml_st = append_dml(options, 0);
      if (dml_st == NULL) {
        active_dml = 1;
      } else {
        /* DirectML unavailable (e.g. VM without DX12 GPU): fall back cleanly to CPU. */
        api->ReleaseStatus(dml_st);
      }
    }
  }
#else
  (void)prefer_gpu;
#endif
  if (!create_failed) {
#ifdef _WIN32
    wchar_t* wide_model = utf8_to_wide(model_path);
    if (wide_model == NULL) {
      set_err(err, err_n, "failed to convert model path to UTF-16");
      create_failed = 1;
    } else {
      create_failed = check(
          api, api->CreateSession(session->env, wide_model, options, &session->session), err,
          err_n);
      free(wide_model);
    }
#else
    create_failed = check(
        api, api->CreateSession(session->env, model_path, options, &session->session), err, err_n);
#endif
  }
  if (create_failed) {
    api->ReleaseSessionOptions(options);
    api->ReleaseEnv(session->env);
    free(session);
    return 3;
  }
  api->ReleaseSessionOptions(options);
  if (check(api, api->GetAllocatorWithDefaultOptions(&session->allocator), err, err_n)) {
    api->ReleaseSession(session->session);
    api->ReleaseEnv(session->env);
    free(session);
    return 3;
  }
  *out = session;
  return 0;
}

void vp_ort_close(VpOrt* session) {
  if (session == NULL) {
    return;
  }
  if (session->session != NULL) {
    session->api->ReleaseSession(session->session);
  }
  if (session->env != NULL) {
    session->api->ReleaseEnv(session->env);
  }
  free(session);
}

static int append_tensor(const OrtApi* api, OrtAllocator* allocator, OrtSession* session, int input,
                         size_t index, char* buf, size_t n, size_t* used, char* err, size_t err_n) {
  char* name = NULL;
  OrtTypeInfo* type_info = NULL;
  const OrtTensorTypeAndShapeInfo* tensor = NULL;
  ONNXTensorElementDataType element = ONNX_TENSOR_ELEMENT_DATA_TYPE_UNDEFINED;
  size_t rank = 0;
  int64_t dims[8];
  int written;
  size_t i;
  if (input) {
    if (check(api, api->SessionGetInputName(session, index, allocator, &name), err, err_n) ||
        check(api, api->SessionGetInputTypeInfo(session, index, &type_info), err, err_n)) {
      return 1;
    }
  } else if (check(api, api->SessionGetOutputName(session, index, allocator, &name), err, err_n) ||
             check(api, api->SessionGetOutputTypeInfo(session, index, &type_info), err, err_n)) {
    return 1;
  }
  if (check(api, api->CastTypeInfoToTensorInfo(type_info, &tensor), err, err_n) ||
      check(api, api->GetTensorElementType(tensor, &element), err, err_n) ||
      check(api, api->GetDimensionsCount(tensor, &rank), err, err_n)) {
    api->ReleaseTypeInfo(type_info);
    allocator->Free(allocator, name);
    return 1;
  }
  if (rank > 8) {
    set_err(err, err_n, "tensor rank above 8 is not supported");
    api->ReleaseTypeInfo(type_info);
    allocator->Free(allocator, name);
    return 1;
  }
  if (rank > 0 && check(api, api->GetDimensions(tensor, dims, rank), err, err_n)) {
    api->ReleaseTypeInfo(type_info);
    allocator->Free(allocator, name);
    return 1;
  }
  written = snprintf(buf + *used, n - *used, "%s\t%zu\t%s\t%d\t%zu", input ? "input" : "output",
                     index, name, (int)element, rank);
  if (written < 0 || (size_t)written >= n - *used) {
    set_err(err, err_n, "model description does not fit");
    api->ReleaseTypeInfo(type_info);
    allocator->Free(allocator, name);
    return 1;
  }
  *used += (size_t)written;
  for (i = 0; i < rank; i++) {
    written = snprintf(buf + *used, n - *used, "%c%ld", i == 0 ? '\t' : ',', (long)dims[i]);
    if (written < 0 || (size_t)written >= n - *used) {
      set_err(err, err_n, "model description does not fit");
      api->ReleaseTypeInfo(type_info);
      allocator->Free(allocator, name);
      return 1;
    }
    *used += (size_t)written;
  }
  if (*used + 2 >= n) {
    set_err(err, err_n, "model description does not fit");
    api->ReleaseTypeInfo(type_info);
    allocator->Free(allocator, name);
    return 1;
  }
  buf[(*used)++] = '\n';
  buf[*used] = '\0';
  api->ReleaseTypeInfo(type_info);
  allocator->Free(allocator, name);
  return 0;
}

int vp_ort_describe(VpOrt* session, char* buf, size_t n, char* err, size_t err_n) {
  size_t inputs = 0;
  size_t outputs = 0;
  size_t used = 0;
  size_t i;
  if (session == NULL || buf == NULL || n < 2) {
    set_err(err, err_n, "describe buffer is missing");
    return 2;
  }
  buf[0] = '\0';
  if (check(session->api, session->api->SessionGetInputCount(session->session, &inputs), err,
            err_n) ||
      check(session->api, session->api->SessionGetOutputCount(session->session, &outputs), err,
            err_n)) {
    return 3;
  }
  for (i = 0; i < inputs; i++) {
    if (append_tensor(session->api, session->allocator, session->session, 1, i, buf, n, &used, err,
                      err_n)) {
      return 3;
    }
  }
  for (i = 0; i < outputs; i++) {
    if (append_tensor(session->api, session->allocator, session->session, 0, i, buf, n, &used, err,
                      err_n)) {
      return 3;
    }
  }
  return 0;
}

static size_t element_size(ONNXTensorElementDataType type) {
  switch (type) {
    case ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT:
      return 4;
    case ONNX_TENSOR_ELEMENT_DATA_TYPE_UINT8:
      return 1;
    default:
      return 0;
  }
}

int vp_ort_run(VpOrt* session, const VpTensorView* inputs, size_t n_in,
               const char* const* output_names, size_t n_out, VpTensorOut* outputs, char* err,
               size_t err_n) {
  const OrtApi* api;
  OrtMemoryInfo* memory = NULL;
  OrtValue* in_vals[8] = {0};
  OrtValue* out_vals[8] = {0};
  const char* in_names[8];
  size_t i;
  int rc = 4;
  if (session == NULL || (n_in > 0 && inputs == NULL) || (n_out > 0 && outputs == NULL) ||
      n_in > 8 || n_out > 8 || n_out == 0) {
    set_err(err, err_n, "invalid run arguments");
    return 2;
  }
  api = session->api;
  for (i = 0; i < n_out; i++) {
    memset(&outputs[i], 0, sizeof(outputs[i]));
  }
  if (check(api, api->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &memory), err,
            err_n)) {
    return 3;
  }
  for (i = 0; i < n_in; i++) {
    enum ONNXTensorElementDataType type;
    if (inputs[i].name == NULL || inputs[i].data == NULL || inputs[i].shape == NULL) {
      set_err(err, err_n, "input tensor is incomplete");
      rc = 2;
      goto cleanup;
    }
    if (inputs[i].dtype == 1) {
      type = ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT;
    } else if (inputs[i].dtype == 2) {
      type = ONNX_TENSOR_ELEMENT_DATA_TYPE_UINT8;
    } else if (inputs[i].dtype == 6) {
      type = ONNX_TENSOR_ELEMENT_DATA_TYPE_INT32;
    } else {
      set_err(err, err_n, "input dtype must be float32, uint8 or int32");
      rc = 2;
      goto cleanup;
    }
    in_names[i] = inputs[i].name;
    if (check(api,
              api->CreateTensorWithDataAsOrtValue(memory, (void*)inputs[i].data, inputs[i].nbytes,
                                                  inputs[i].shape, inputs[i].rank, type,
                                                  &in_vals[i]),
              err, err_n)) {
      rc = 3;
      goto cleanup;
    }
  }
  if (check(api,
            api->Run(session->session, NULL, in_names, (const OrtValue* const*)in_vals, n_in,
                     output_names, n_out, out_vals),
            err, err_n)) {
    rc = 4;
    goto cleanup;
  }
  for (i = 0; i < n_out; i++) {
    OrtTensorTypeAndShapeInfo* info = NULL;
    ONNXTensorElementDataType type = ONNX_TENSOR_ELEMENT_DATA_TYPE_UNDEFINED;
    size_t rank = 0;
    size_t count = 1;
    size_t bytes;
    size_t d;
    void* raw = NULL;
    const char* name = output_names[i] != NULL ? output_names[i] : "";
    if (check(api, api->GetTensorTypeAndShape(out_vals[i], &info), err, err_n)) {
      rc = 4;
      goto cleanup;
    }
    if (check(api, api->GetTensorElementType(info, &type), err, err_n) ||
        check(api, api->GetDimensionsCount(info, &rank), err, err_n)) {
      api->ReleaseTensorTypeAndShapeInfo(info);
      rc = 4;
      goto cleanup;
    }
    if (rank > 8 || element_size(type) == 0) {
      api->ReleaseTensorTypeAndShapeInfo(info);
      set_err(err, err_n, "output tensor type or rank is not supported");
      rc = 4;
      goto cleanup;
    }
    outputs[i].dtype = (int32_t)type;
    outputs[i].rank = (int32_t)rank;
    if (rank > 0 && check(api, api->GetDimensions(info, outputs[i].shape, rank), err, err_n)) {
      api->ReleaseTensorTypeAndShapeInfo(info);
      rc = 4;
      goto cleanup;
    }
    api->ReleaseTensorTypeAndShapeInfo(info);
    for (d = 0; d < rank; d++) {
      if (outputs[i].shape[d] < 0) {
        set_err(err, err_n, "output shape is symbolic");
        rc = 4;
        goto cleanup;
      }
      count *= (size_t)outputs[i].shape[d];
    }
    bytes = count * element_size(type);
    if (check(api, api->GetTensorMutableData(out_vals[i], &raw), err, err_n) || raw == NULL) {
      rc = 4;
      goto cleanup;
    }
    outputs[i].data = malloc(bytes == 0 ? 1 : bytes);
    if (outputs[i].data == NULL) {
      set_err(err, err_n, "out of memory copying model output");
      rc = 3;
      goto cleanup;
    }
    memcpy(outputs[i].data, raw, bytes);
    outputs[i].nbytes = bytes;
    snprintf(outputs[i].name, sizeof(outputs[i].name), "%s", name);
    (void)name;
  }
  rc = 0;
cleanup:
  if (rc != 0) {
    for (i = 0; i < n_out; i++) {
      free(outputs[i].data);
      outputs[i].data = NULL;
      outputs[i].nbytes = 0;
    }
  }
  for (i = 0; i < n_in; i++) {
    if (in_vals[i] != NULL) {
      api->ReleaseValue(in_vals[i]);
    }
  }
  for (i = 0; i < n_out; i++) {
    if (out_vals[i] != NULL) {
      api->ReleaseValue(out_vals[i]);
    }
  }
  if (memory != NULL) {
    api->ReleaseMemoryInfo(memory);
  }
  return rc;
}

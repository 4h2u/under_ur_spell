use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;
use std::ptr;

use crate::SidecarError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TensorInfo {
    pub role: String,
    pub index: usize,
    pub name: String,
    pub dtype: i32,
    pub rank: usize,
    pub dims: Vec<i64>,
}

#[derive(Clone, Debug)]
pub struct OwnedTensor {
    #[allow(dead_code)]
    pub name: String,
    pub dtype: i32,
    pub shape: Vec<i64>,
    pub bytes: Vec<u8>,
}

pub struct Input<'a> {
    pub name: &'a str,
    pub dtype: i32,
    pub shape: &'a [i64],
    pub bytes: &'a [u8],
}

pub struct Session {
    raw: *mut VpOrt,
    version: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { vp_ort_close(self.raw) };
            self.raw = ptr::null_mut();
        }
    }
}

impl Session {
    pub fn open(model: &Path, threads: i32) -> Result<Self, SidecarError> {
        Self::open_with_device(model, threads, false)
    }

    pub fn open_with_device(
        model: &Path,
        threads: i32,
        prefer_gpu: bool,
    ) -> Result<Self, SidecarError> {
        ensure_loaded()?;
        let path = CString::new(model.to_string_lossy().as_bytes())
            .map_err(|_| SidecarError::Model("model path contains NUL".into()))?;
        let mut raw = ptr::null_mut();
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ort_open_with_device(
                path.as_ptr(),
                threads,
                i32::from(prefer_gpu),
                &mut raw,
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 || raw.is_null() {
            return Err(SidecarError::Model(err_text(&err)));
        }
        let version_ptr = unsafe { vp_ort_runtime_version() };
        let version = if version_ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(version_ptr) }
                .to_string_lossy()
                .into_owned()
        };
        Ok(Self { raw, version })
    }

    pub fn version(&self) -> String {
        self.version.clone()
    }

    pub fn provider(&self) -> String {
        let ptr = unsafe { vp_ort_provider() };
        if ptr.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn gpu_used(&self) -> bool {
        self.provider() == "DmlExecutionProvider"
    }

    pub fn describe(&self) -> Result<String, SidecarError> {
        let mut buf = vec![0u8; 8192];
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ort_describe(
                self.raw,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Model(err_text(&err)));
        }
        let end = buf.iter().position(|byte| *byte == 0).unwrap_or(buf.len());
        String::from_utf8(buf[..end].to_vec())
            .map_err(|_| SidecarError::Model("model description is not utf-8".into()))
    }

    pub fn run(
        &self,
        inputs: &[Input<'_>],
        outputs: &[&str],
    ) -> Result<Vec<OwnedTensor>, SidecarError> {
        if inputs.len() > 8 || outputs.is_empty() || outputs.len() > 8 {
            return Err(SidecarError::Runtime("too many tensors for one run".into()));
        }
        let mut names: Vec<CString> = Vec::new();
        let mut views = Vec::new();
        for input in inputs {
            let name = CString::new(input.name)
                .map_err(|_| SidecarError::Runtime("tensor name contains NUL".into()))?;
            views.push(VpTensorView {
                name: name.as_ptr(),
                dtype: input.dtype,
                _pad: 0,
                shape: input.shape.as_ptr(),
                rank: input.shape.len(),
                data: input.bytes.as_ptr() as *const c_void,
                nbytes: input.bytes.len(),
            });
            names.push(name);
        }
        let out_names: Vec<CString> = outputs
            .iter()
            .map(|name| {
                CString::new(*name).map_err(|_| SidecarError::Runtime("bad output name".into()))
            })
            .collect::<Result<_, _>>()?;
        let out_ptrs: Vec<*const c_char> = out_names.iter().map(|name| name.as_ptr()).collect();
        let mut outs: [VpTensorOut; 8] = core::array::from_fn(|_| VpTensorOut::default());
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ort_run(
                self.raw,
                views.as_ptr(),
                views.len(),
                out_ptrs.as_ptr(),
                out_ptrs.len(),
                outs.as_mut_ptr(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Runtime(err_text(&err)));
        }
        const MAX_TENSOR_BYTES: usize = 512 * 1024 * 1024;
        let mut owned = Vec::new();
        let mut first_err: Option<SidecarError> = None;
        for slot in outs.into_iter().take(outputs.len()) {
            let name_end = slot
                .name
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(slot.name.len());
            let name = String::from_utf8_lossy(&slot.name[..name_end]).into_owned();
            let rank = usize::try_from(slot.rank).ok().filter(|&r| r <= slot.shape.len());
            let bytes = if slot.data.is_null() {
                Vec::new()
            } else if slot.nbytes > MAX_TENSOR_BYTES || rank.is_none() {
                unsafe { vp_ort_free(slot.data as *mut c_void) };
                if first_err.is_none() {
                    first_err = Some(SidecarError::Runtime(
                        "ONNX output tensor rank or byte size exceeds safety limits".into(),
                    ));
                }
                continue;
            } else {
                let copy = unsafe { std::slice::from_raw_parts(slot.data, slot.nbytes) }.to_vec();
                unsafe { vp_ort_free(slot.data as *mut c_void) };
                copy
            };
            let Some(rank) = rank else {
                if first_err.is_none() {
                    first_err = Some(SidecarError::Runtime(
                        "ONNX output tensor rank exceeds shape buffer".into(),
                    ));
                }
                continue;
            };
            owned.push(OwnedTensor {
                name,
                dtype: slot.dtype,
                shape: slot.shape[..rank].to_vec(),
                bytes,
            });
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(owned)
    }
}

pub fn parse_describe(text: &str) -> Result<Vec<TensorInfo>, SidecarError> {
    let mut out = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let mut parts = line.split('\t');
        let role = parts.next().unwrap_or("").to_owned();
        let index = parts
            .next()
            .unwrap_or("0")
            .parse()
            .map_err(|_| SidecarError::Model("bad model description".into()))?;
        let name = parts.next().unwrap_or("").to_owned();
        let dtype = parts
            .next()
            .unwrap_or("0")
            .parse()
            .map_err(|_| SidecarError::Model("bad model dtype".into()))?;
        let rank: usize = parts
            .next()
            .unwrap_or("0")
            .parse()
            .map_err(|_| SidecarError::Model("bad model rank".into()))?;
        let dims = parts
            .next()
            .unwrap_or("")
            .split(',')
            .filter(|item| !item.is_empty())
            .map(|item| {
                item.parse()
                    .map_err(|_| SidecarError::Model("bad model dimension".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if name.is_empty() || dims.len() != rank {
            return Err(SidecarError::Model(format!("bad tensor line: {line}")));
        }
        out.push(TensorInfo {
            role,
            index,
            name,
            dtype,
            rank,
            dims,
        });
    }
    Ok(out)
}

fn err_text(buf: &[u8]) -> String {
    let end = buf.iter().position(|byte| *byte == 0).unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
    if text.is_empty() {
        "ONNX Runtime failed".into()
    } else {
        text
    }
}

fn ensure_loaded() -> Result<(), SidecarError> {
    let path = crate::ort_backend::library_path()?;
    let c_path = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| SidecarError::Runtime("runtime library path contains NUL".into()))?;
    let mut err = [0u8; 512];
    let code = unsafe { vp_ort_load(c_path.as_ptr(), err.as_mut_ptr() as *mut c_char, err.len()) };
    if code != 0 {
        return Err(SidecarError::Runtime(err_text(&err)));
    }
    Ok(())
}

#[cfg(feature = "ort")]
fn library_path() -> Result<std::path::PathBuf, SidecarError> {
    const BLOB: &[u8] = include_bytes!(env!("VPAINT_ORT_BLOB"));
    extract_blob(BLOB)
}

#[cfg(not(feature = "ort"))]
fn library_path() -> Result<std::path::PathBuf, SidecarError> {
    Err(SidecarError::Runtime(
        "this build has no ONNX Runtime. Rebuild with --features ort and ORT_ROOT. \
         Nothing is downloaded at runtime."
            .into(),
    ))
}

#[cfg(feature = "ort")]
const ORT_LIB_NAME: &str = if cfg!(target_os = "windows") {
    "onnxruntime.dll"
} else {
    "libonnxruntime.so.1.32.0"
};

#[cfg(feature = "ort")]
fn extract_blob(bytes: &[u8]) -> Result<std::path::PathBuf, SidecarError> {
    let exe = std::env::current_exe()
        .map_err(|err| SidecarError::Runtime(format!("could not locate sidecar: {err}")))?;
    let beside = exe
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join(ORT_LIB_NAME);
    if write_if_needed(&beside, bytes).is_ok() {
        return Ok(beside);
    }
    let cache = cache_dir()?.join(ORT_LIB_NAME);
    write_if_needed(&cache, bytes)?;
    Ok(cache)
}

#[cfg(feature = "ort")]
fn cache_dir() -> Result<std::path::PathBuf, SidecarError> {
    let root = if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    } else if let Some(cache) = std::env::var_os("XDG_CACHE_HOME") {
        std::path::PathBuf::from(cache)
    } else if let Some(home) = std::env::var_os("HOME") {
        std::path::PathBuf::from(home).join(".cache")
    } else {
        std::env::temp_dir()
    };
    let dir = root.join("vpaint").join("ort");
    std::fs::create_dir_all(&dir)
        .map_err(|err| SidecarError::Runtime(format!("could not create runtime cache: {err}")))?;
    Ok(dir)
}

#[cfg(feature = "ort")]
fn write_if_needed(path: &std::path::Path, bytes: &[u8]) -> Result<(), SidecarError> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if !meta.file_type().is_file() {
            return Err(SidecarError::Runtime(format!(
                "refusing non-regular ONNX Runtime cache entry: {}",
                path.display()
            )));
        }
        if meta.len() == bytes.len() as u64
            && std::fs::read(path).ok().as_deref() == Some(bytes)
        {
            return Ok(());
        }
    }
    let tmp = path.with_file_name(format!(".{ORT_LIB_NAME}.{}.partial", std::process::id()));
    std::fs::write(&tmp, bytes)
        .map_err(|err| SidecarError::Runtime(format!("could not extract ONNX Runtime: {err}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(&tmp)
            .map_err(|err| SidecarError::Runtime(err.to_string()))?
            .permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&tmp, permissions)
            .map_err(|err| SidecarError::Runtime(err.to_string()))?;
    }
    #[cfg(target_os = "windows")]
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            #[cfg(target_os = "windows")]
            if matches!(
                err.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::AlreadyExists
            ) && std::fs::metadata(path)
                .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
            {
                let _ = std::fs::remove_file(&tmp);
                return Ok(());
            }
            let _ = std::fs::remove_file(&tmp);
            Err(SidecarError::Runtime(format!(
                "could not publish ONNX Runtime library: {err}"
            )))
        }
    }
}

#[repr(C)]
struct VpTensorView {
    name: *const c_char,
    dtype: c_int,
    _pad: c_int,
    shape: *const i64,
    rank: usize,
    data: *const c_void,
    nbytes: usize,
}

#[repr(C)]
struct VpTensorOut {
    name: [u8; 128],
    dtype: i32,
    rank: i32,
    shape: [i64; 8],
    data: *mut u8,
    nbytes: usize,
}

impl Default for VpTensorOut {
    fn default() -> Self {
        Self {
            name: [0; 128],
            dtype: 0,
            rank: 0,
            shape: [0; 8],
            data: ptr::null_mut(),
            nbytes: 0,
        }
    }
}

#[repr(C)]
struct VpOrt {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn vp_ort_load(library_path: *const c_char, err: *mut c_char, err_n: usize) -> c_int;
    fn vp_ort_open_with_device(
        model_path: *const c_char,
        threads: c_int,
        prefer_gpu: c_int,
        out: *mut *mut VpOrt,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ort_close(session: *mut VpOrt);
    fn vp_ort_runtime_version() -> *const c_char;
    fn vp_ort_provider() -> *const c_char;
    fn vp_ort_describe(
        session: *mut VpOrt,
        buf: *mut c_char,
        n: usize,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ort_run(
        session: *mut VpOrt,
        inputs: *const VpTensorView,
        n_in: usize,
        output_names: *const *const c_char,
        n_out: usize,
        outputs: *mut VpTensorOut,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ort_free(ptr: *mut c_void);
}

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::ptr;

use crate::SidecarError;

pub struct NcnnSession {
    raw: *mut VpNcnn,
    pub gpu_used: bool,
    pub gpu_name: String,
}

impl Drop for NcnnSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { vp_ncnn_close(self.raw) };
            self.raw = ptr::null_mut();
        }
    }
}

impl NcnnSession {
    pub fn open(
        param: &Path,
        bin: &Path,
        use_vulkan: bool,
        threads: i32,
    ) -> Result<Self, SidecarError> {
        let param_c = CString::new(param.to_string_lossy().as_bytes())
            .map_err(|_| SidecarError::Model("param path contains NUL".into()))?;
        let bin_c = CString::new(bin.to_string_lossy().as_bytes())
            .map_err(|_| SidecarError::Model("bin path contains NUL".into()))?;
        let mut raw = ptr::null_mut();
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ncnn_open(
                param_c.as_ptr(),
                bin_c.as_ptr(),
                if use_vulkan { 1 } else { 0 },
                threads,
                &mut raw,
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 || raw.is_null() {
            return Err(SidecarError::Model(err_text(&err)));
        }
        let gpu_name = if use_vulkan {
            unsafe { CStr::from_ptr(vp_ncnn_gpu_name(0)) }
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        };
        Ok(Self {
            raw,
            gpu_used: use_vulkan,
            gpu_name,
        })
    }

    pub fn run_u2net(&self, input_nchw_320: &[f32]) -> Result<Vec<f32>, SidecarError> {
        if input_nchw_320.len() != 3 * 320 * 320 {
            return Err(SidecarError::Runtime(
                "u2net ncnn input must be 3x320x320 floats".into(),
            ));
        }
        let mut out = vec![0f32; 320 * 320];
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ncnn_run_u2net(
                self.raw,
                input_nchw_320.as_ptr(),
                out.as_mut_ptr(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Runtime(err_text(&err)));
        }
        Ok(out)
    }

    pub fn run_migan(
        &self,
        image_nchw_512: &[f32],
        mask_512: &[f32],
    ) -> Result<Vec<f32>, SidecarError> {
        if image_nchw_512.len() != 3 * 512 * 512 {
            return Err(SidecarError::Runtime(
                "migan ncnn image input must be 3x512x512 floats".into(),
            ));
        }
        if mask_512.len() != 512 * 512 {
            return Err(SidecarError::Runtime(
                "migan ncnn mask input must be 512x512 floats".into(),
            ));
        }
        let mut out = vec![0f32; 3 * 512 * 512];
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ncnn_run_migan(
                self.raw,
                image_nchw_512.as_ptr(),
                mask_512.as_ptr(),
                out.as_mut_ptr(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Runtime(err_text(&err)));
        }
        Ok(out)
    }

    pub fn run_ddcolor(&self, input_nchw_256: &[f32]) -> Result<Vec<f32>, SidecarError> {
        if input_nchw_256.len() != 3 * 256 * 256 {
            return Err(SidecarError::Runtime(
                "ddcolor ncnn input must be 3x256x256 floats".into(),
            ));
        }
        let mut out = vec![0f32; 2 * 256 * 256];
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ncnn_run_ddcolor(
                self.raw,
                input_nchw_256.as_ptr(),
                out.as_mut_ptr(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Runtime(err_text(&err)));
        }
        Ok(out)
    }

    pub fn run_zhang2016(&self, input_l_256: &[f32]) -> Result<Vec<f32>, SidecarError> {
        if input_l_256.len() != 256 * 256 {
            return Err(SidecarError::Runtime(
                "zhang2016 ncnn input must be 1x256x256 floats".into(),
            ));
        }
        let mut out = vec![0f32; 2 * 256 * 256];
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ncnn_run_zhang2016(
                self.raw,
                input_l_256.as_ptr(),
                out.as_mut_ptr(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Runtime(err_text(&err)));
        }
        Ok(out)
    }

    pub fn run_deoldify(&self, input_nchw_256: &[f32]) -> Result<Vec<f32>, SidecarError> {
        if input_nchw_256.len() != 3 * 256 * 256 {
            return Err(SidecarError::Runtime(
                "deoldify ncnn input must be 3x256x256 floats".into(),
            ));
        }
        let mut out = vec![0f32; 3 * 256 * 256];
        let mut err = [0u8; 512];
        let code = unsafe {
            vp_ncnn_run_deoldify(
                self.raw,
                input_nchw_256.as_ptr(),
                out.as_mut_ptr(),
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        if code != 0 {
            return Err(SidecarError::Runtime(err_text(&err)));
        }
        Ok(out)
    }
}

pub fn gpu_count() -> i32 {
    unsafe { vp_ncnn_gpu_count() }
}

pub fn gpu_name(index: i32) -> String {
    unsafe { CStr::from_ptr(vp_ncnn_gpu_name(index)) }
        .to_string_lossy()
        .into_owned()
}

pub fn ncnn_feature_linked() -> bool {
    cfg!(feature = "ncnn")
}

fn err_text(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
    if text.is_empty() {
        "ncnn failed".into()
    } else {
        text
    }
}

#[repr(C)]
struct VpNcnn {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn vp_ncnn_gpu_count() -> c_int;
    fn vp_ncnn_gpu_name(index: c_int) -> *const c_char;
    fn vp_ncnn_open(
        param_path: *const c_char,
        bin_path: *const c_char,
        use_vulkan: c_int,
        threads: c_int,
        out: *mut *mut VpNcnn,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ncnn_close(net: *mut VpNcnn);
    fn vp_ncnn_run_u2net(
        net: *mut VpNcnn,
        input_nchw_320: *const f32,
        output_320: *mut f32,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ncnn_run_migan(
        net: *mut VpNcnn,
        image_nchw_512: *const f32,
        mask_512: *const f32,
        output_nchw_512: *mut f32,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ncnn_run_ddcolor(
        net: *mut VpNcnn,
        input_nchw_256: *const f32,
        output_ab_256: *mut f32,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ncnn_run_zhang2016(
        net: *mut VpNcnn,
        input_l_256: *const f32,
        output_ab_256: *mut f32,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
    fn vp_ncnn_run_deoldify(
        net: *mut VpNcnn,
        input_nchw_256: *const f32,
        output_rgb_256: *mut f32,
        err: *mut c_char,
        err_n: usize,
    ) -> c_int;
}

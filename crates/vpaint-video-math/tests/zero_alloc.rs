//! Verifies that `separable_gaussian_blur_rgba_f32` performs zero heap allocations
//! when given a caller-owned `scratch` buffer.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use vpaint_video_math::{gaussian_kernel_1d, separable_gaussian_blur_rgba_f32};

struct CountingAlloc;

static TRACKING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

#[test]
fn separable_gaussian_blur_performs_zero_allocations() {
    let w = 32;
    let h = 24;
    let kernel = gaussian_kernel_1d(2.0);
    let src = vec![0.5_f32; w * h * 4];
    let mut dst = vec![0.0_f32; w * h * 4];
    let mut scratch = vec![0.0_f32; w * h * 4];

    ALLOC_COUNT.store(0, Ordering::SeqCst);
    TRACKING.store(true, Ordering::SeqCst);
    let res = separable_gaussian_blur_rgba_f32(&src, &mut dst, &mut scratch, w, h, &kernel);
    TRACKING.store(false, Ordering::SeqCst);

    res.unwrap();
    assert_eq!(ALLOC_COUNT.load(Ordering::SeqCst), 0);
}

pub mod devices;
pub mod export_clip;
pub mod gst;
pub mod map;
pub mod mpegts;
pub mod nmea;
pub mod scan;
pub mod settings;
pub mod ui;

/// Returns freed heap pages to the OS and keeps glibc's per-thread arenas bounded on Linux.
pub fn trim_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        malloc_trim(0);
    }
}

/// Applies allocator limits early, before playback and renderer threads create arenas.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        mallopt(-8, 2); // M_ARENA_MAX
        mallopt(-1, 128 * 1024); // M_TRIM_THRESHOLD
        mallopt(-3, 256 * 1024); // M_MMAP_THRESHOLD
    }
}

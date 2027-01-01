//! GStreamer decoder ranking for Linux playback.
//!
//! Rune already prefers matching-GPU VA-API decoders when they are present in the registry.
//! We keep hardware H.264 on by default, prefer `faad` for AAC (avoiding the large libgstlibav
//! dependency), and let the user opt in/out of hardware HEVC (`vah265dec`).

use std::sync::atomic::{AtomicBool, Ordering};

static ENV_OWNED: AtomicBool = AtomicBool::new(false);

const BASE_RANKS: &str = "vah264dec:512,openh264dec:256,avdec_h264:128,faad:512,avdec_aac:128";

fn rank_env(hardware_hevc: bool) -> String {
    let hevc = if hardware_hevc {
        "vah265dec:512,nvh265dec:512"
    } else {
        "vah265dec:0,nvh265dec:0"
    };
    format!("{hevc},{BASE_RANKS}")
}

/// Configures the process-wide GStreamer feature ranks before GStreamer is initialized.
/// An explicitly set `GST_PLUGIN_FEATURE_RANK` from the environment wins.
pub fn configure_ranks(hardware_hevc: bool) {
    if std::env::var_os("GST_PLUGIN_FEATURE_RANK").is_none() {
        // SAFETY: called at startup before the UI/GStreamer starts any worker threads.
        unsafe {
            std::env::set_var("GST_PLUGIN_FEATURE_RANK", rank_env(hardware_hevc));
        }
        ENV_OWNED.store(true, Ordering::Relaxed);
    }
}

/// Applies a settings change immediately when GStreamer is already loaded; otherwise updates
/// the environment for the first player pipeline.
pub fn set_hardware_hevc(enabled: bool) {
    if !ENV_OWNED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: only updates our own environment string before future GStreamer reads, or while
    // GStreamer is already initialized (the variable is not read again after init).
    unsafe {
        std::env::set_var("GST_PLUGIN_FEATURE_RANK", rank_env(enabled));
    }
    set_loaded_gst_hevc_rank(enabled);
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn set_loaded_gst_hevc_rank(enabled: bool) {
    use std::ffi::{CStr, c_char, c_uint, c_void};

    type RegistryGet = unsafe extern "C" fn() -> *mut c_void;
    type FactoryGetType = unsafe extern "C" fn() -> usize;
    type FindFeature = unsafe extern "C" fn(*mut c_void, *const c_char, usize) -> *mut c_void;
    type SetRank = unsafe extern "C" fn(*mut c_void, c_uint);

    // SAFETY: libgstreamer is already loaded when Rune has created a player; RTLD_NOLOAD returns
    // null otherwise and we leave the updated env for the first GStreamer init.
    unsafe {
        let handle = libc::dlopen(
            c"libgstreamer-1.0.so.0".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_NOLOAD,
        );
        if handle.is_null() {
            return;
        }
        let load = |name: &CStr| -> *mut c_void { libc::dlsym(handle, name.as_ptr()) };
        let registry_get = load(c"gst_registry_get");
        let factory_get_type = load(c"gst_element_factory_get_type");
        let find_feature = load(c"gst_registry_find_feature");
        let set_rank = load(c"gst_plugin_feature_set_rank");
        if !registry_get.is_null()
            && !factory_get_type.is_null()
            && !find_feature.is_null()
            && !set_rank.is_null()
        {
            let registry_get: RegistryGet = std::mem::transmute(registry_get);
            let factory_get_type: FactoryGetType = std::mem::transmute(factory_get_type);
            let find_feature: FindFeature = std::mem::transmute(find_feature);
            let set_rank: SetRank = std::mem::transmute(set_rank);
            let registry = registry_get();
            let factory_type = factory_get_type();
            for name in [c"vah265dec".as_ptr(), c"nvh265dec".as_ptr()] {
                let feature = find_feature(registry, name, factory_type);
                if !feature.is_null() {
                    set_rank(feature, if enabled { 512 } else { 0 });
                }
            }
        }
        libc::dlclose(handle);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn set_loaded_gst_hevc_rank(_enabled: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_env_toggles_hardware_hevc() {
        assert!(rank_env(true).contains("vah265dec:512"));
        assert!(rank_env(false).contains("vah265dec:0"));
        assert!(rank_env(true).contains("nvh265dec:512"));
        assert!(rank_env(true).contains("vah264dec:512"));
    }
}

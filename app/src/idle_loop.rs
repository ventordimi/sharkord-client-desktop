//! Lets the main thread sleep. Chromium adds a source of its own to the loop of
//! GLib, which this app's window library runs. While that loop is not run by
//! Chromium itself the source has nothing to do, but answers "in 0 ms" when it is
//! asked how long to wait, over and over: that took a whole core. Its real work
//! comes in by another way, see `external_message_pump` in tauri-runtime-cef.

use gtk4::glib::{self, ffi, translate::ToGlibPtr};
use std::os::raw::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// As often as Chromium is run at the least. A menu or a dialog of its own runs
/// the loop itself, and its work can come late by this once.
const NAP_MS: c_int = 1000 / 30;

/// Far more than there are after the start.
const SOURCES: u32 = 1000;

static ORIGINAL: OnceLock<ffi::GSourceFuncs> = OnceLock::new();
/// Whether there was work when it was asked last.
static HAD_WORK: AtomicBool = AtomicBool::new(true);

unsafe extern "C" fn prepare(source: *mut ffi::GSource, timeout: *mut c_int) -> ffi::gboolean {
    let Some(prepare) = ORIGINAL.get().and_then(|original| original.prepare) else {
        return ffi::GFALSE;
    };
    let is_ready = unsafe { prepare(source, timeout) };

    if is_ready == ffi::GFALSE && !HAD_WORK.load(Ordering::Relaxed) {
        // SAFETY: GLib hands over a place for it, or none
        if let Some(timeout) = unsafe { timeout.as_mut() }.filter(|timeout| **timeout == 0) {
            *timeout = NAP_MS;
        }
    }

    is_ready
}

unsafe extern "C" fn check(source: *mut ffi::GSource) -> ffi::gboolean {
    let Some(check) = ORIGINAL.get().and_then(|original| original.check) else {
        return ffi::GFALSE;
    };
    let has_work = unsafe { check(source) };

    HAD_WORK.store(has_work != ffi::GFALSE, Ordering::Relaxed);

    has_work
}

/// Whether this is code of Chromium's library.
fn is_of_chromium(function: *const c_void) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();

    // SAFETY: only looks the address up, and tells whether it filled `info`
    unsafe {
        if libc::dladdr(function, info.as_mut_ptr()) == 0 {
            return false;
        }

        let name = info.assume_init().dli_fname;

        !name.is_null() && std::ffi::CStr::from_ptr(name).to_bytes().ends_with(b"libcef.so")
    }
}

/// On the main thread, once Chromium runs.
pub fn allow() {
    let context = glib::MainContext::default();

    for id in 1..SOURCES {
        // SAFETY: the source stays, Chromium keeps it until the end, and only
        // this thread runs the loop
        unsafe {
            let source = ffi::g_main_context_find_source_by_id(context.to_glib_none().0, id);

            if source.is_null() || (*source).source_funcs.is_null() {
                continue;
            }

            let functions = &*(*source).source_funcs;
            let Some(prepare_of_it) = functions.prepare else {
                continue;
            };

            // the other ones of Chromium are for events of the windows
            if ffi::g_source_get_priority(source) != ffi::G_PRIORITY_DEFAULT_IDLE
                || !is_of_chromium(prepare_of_it as *const c_void)
                || ORIGINAL.set(*functions).is_err()
            {
                continue;
            }

            let ours = Box::leak(Box::new(ffi::GSourceFuncs {
                prepare: Some(prepare),
                check: Some(check),
                ..*functions
            }));

            (*source).source_funcs = ours;

            return;
        }
    }

    log::warn!("the main loop of Chromium was not found, the app may keep a core busy");
}

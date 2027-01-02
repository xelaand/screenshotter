//! Everything that on macOS is done through the system libraries directly.

use std::ffi::c_void;

use crate::lang::t;

#[repr(C)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGWindowLayer: *const c_void;
    static kCGWindowNumber: *const c_void;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(obj: *const c_void);
    fn CFArrayGetCount(arr: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(arr: *const c_void, i: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFNumberGetValue(num: *const c_void, kind: isize, out: *mut c_void) -> bool;
}

/// Numbers of ordinary application windows. The system also counts the menu bar, the Dock
/// (full screen) and the menu bar icons as windows; their layer is non-zero, so we filter them out.
pub fn app_windows() -> std::collections::HashSet<u32> {
    const ON_SCREEN_ONLY: u32 = 1;
    const SINT64: isize = 4; // kCFNumberSInt64Type
    let mut ids = std::collections::HashSet::new();
    unsafe {
        let list = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY, 0);
        if list.is_null() {
            return ids;
        }
        let num = |dict, key| {
            let (v, mut out) = (CFDictionaryGetValue(dict, key), 0i64);
            (!v.is_null() && CFNumberGetValue(v, SINT64, (&raw mut out).cast())).then_some(out)
        };
        for i in 0..CFArrayGetCount(list) {
            let dict = CFArrayGetValueAtIndex(list, i);
            if let (Some(0), Some(id)) = (num(dict, kCGWindowLayer), num(dict, kCGWindowNumber)) {
                ids.insert(id as u32);
            }
        }
        CFRelease(list);
    }
    ids
}

/// Cursor in logical points: the origin is the top-left corner of the main screen,
/// the Y axis points down; xcap reports screens and windows in the same coordinates.
pub fn cursor_pos() -> (i32, i32) {
    unsafe {
        let ev = CGEventCreate(std::ptr::null());
        if ev.is_null() {
            return (0, 0);
        }
        let p = CGEventGetLocation(ev);
        CFRelease(ev);
        (p.x.floor() as i32, p.y.floor() as i32)
    }
}

/// Raises the selection window above the menu bar and the Dock and gives it the keyboard.
/// The system full-screen mode does not fit: it moves the window to a separate Space
/// with an animation and does not cover the strip with the camera notch.
pub fn raise_overlay(w: &winit::window::Window) {
    use objc2::{msg_send, runtime::AnyObject};

    const SCREEN_SAVER_LEVEL: isize = 1000; // NSScreenSaverWindowLevel
    // in all Spaces | does not slide when they switch | allowed over another app's full-screen window
    const BEHAVIOR: usize = 1 << 0 | 1 << 4 | 1 << 8;

    let Some(win) = ns_window(w) else { return };
    unsafe {
        let _: () = msg_send![win, setLevel: SCREEN_SAVER_LEVEL];
        let _: () = msg_send![win, setCollectionBehavior: BEHAVIOR];
        let _: () = msg_send![win, setHasShadow: false];
        let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
        let _: () = msg_send![win, makeKeyAndOrderFront: std::ptr::null::<AnyObject>()];
    }
}

/// Height of the strip with the camera notch on the window's screen, in points; 0 means no notch.
/// The overlay covers this strip too, so hints must be drawn below it.
pub fn notch_height(w: &winit::window::Window) -> f32 {
    use objc2::{encode::{Encode, Encoding}, msg_send, runtime::AnyObject, sel};

    #[repr(C)]
    struct Insets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }
    unsafe impl Encode for Insets {
        const ENCODING: Encoding =
            Encoding::Struct("NSEdgeInsets", &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING]);
    }

    let Some(win) = ns_window(w) else { return 0.0 };
    unsafe {
        let screen: *mut AnyObject = msg_send![win, screen];
        if screen.is_null() {
            return 0.0;
        }
        // safeAreaInsets appeared in macOS 12
        let known: bool = msg_send![screen, respondsToSelector: sel!(safeAreaInsets)];
        if !known {
            return 0.0;
        }
        let insets: Insets = msg_send![screen, safeAreaInsets];
        insets.top as f32
    }
}

/// Whether the "Screen Recording" permission is granted. Without it macOS reports no error
/// and returns a screenshot without other apps' windows: just the wallpaper.
pub fn screen_access() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Explains why the permission is needed and opens the right settings section.
pub fn ask_screen_access() {
    let open = t("Открыть настройки", "Open Settings");
    // the call adds the app to the list in the settings (and shows the system prompt the first time)
    unsafe { CGRequestScreenCaptureAccess() };
    let answer = rfd::MessageDialog::new()
        .set_title(t("Нужно разрешение на запись экрана", "Screen recording permission is needed"))
        .set_description(
            t(
                "Без него macOS отдаёт снимок без окон. Включите Screenshotter в Настройках → \
                 Конфиденциальность и безопасность → Запись экрана и сделайте снимок ещё раз.",
                "Without it macOS returns a screenshot with no windows. Enable Screenshotter in System Settings → \
                 Privacy & Security → Screen Recording and take the screenshot again.",
            ),
        )
        .set_buttons(rfd::MessageButtons::OkCancelCustom(open.into(), t("Отмена", "Cancel").into()))
        .show();
    if matches!(&answer, rfd::MessageDialogResult::Custom(s) if s == open)
        || answer == rfd::MessageDialogResult::Ok
    {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
            .spawn();
    }
}

fn ns_window(w: &winit::window::Window) -> Option<*mut objc2::runtime::AnyObject> {
    use objc2::{msg_send, runtime::AnyObject};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = w.window_handle().ok()?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
    let win: *mut AnyObject = unsafe { msg_send![h.ns_view.as_ptr() as *mut AnyObject, window] };
    (!win.is_null()).then_some(win)
}

/// Video recording relies on the system's recording to a file, which appeared in macOS 15.
pub fn video_supported() -> bool {
    objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= 15
}

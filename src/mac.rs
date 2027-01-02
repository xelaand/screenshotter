//! Всё, что на macOS делается через системные библиотеки напрямую.

use std::ffi::c_void;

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

/// Номера обычных окон программ. Система числит окнами ещё и строку меню, Dock
/// (во весь экран) и значки в строке меню — у них слой не нулевой, их отсеиваем.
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

/// Курсор в логических точках: начало в левом верхнем углу основного экрана,
/// ось Y вниз — в тех же координатах xcap отдаёт экраны и окна.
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

/// Поднимает окно выделения выше строки меню и Dock и отдаёт ему клавиатуру.
/// Системный полноэкранный режим не годится: он уводит окно в отдельный Space
/// с анимацией и не закрывает полосу с вырезом камеры.
pub fn raise_overlay(w: &winit::window::Window) {
    use objc2::{msg_send, runtime::AnyObject};

    const SCREEN_SAVER_LEVEL: isize = 1000; // NSScreenSaverWindowLevel
    // во всех Space | не ездит при их смене | можно поверх чужого полноэкранного окна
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

/// Высота полосы с вырезом камеры на экране окна, в точках; 0 — выреза нет.
/// Оверлей закрывает и эту полосу, поэтому подсказки нужно рисовать ниже неё.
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
        // safeAreaInsets появился в macOS 12
        let known: bool = msg_send![screen, respondsToSelector: sel!(safeAreaInsets)];
        if !known {
            return 0.0;
        }
        let insets: Insets = msg_send![screen, safeAreaInsets];
        insets.top as f32
    }
}

/// Выдано ли разрешение «Запись экрана». Без него macOS не сообщает об ошибке,
/// а отдаёт снимок без чужих окон — одни обои.
pub fn screen_access() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Объясняет, зачем нужно разрешение, и открывает нужный раздел настроек.
pub fn ask_screen_access() {
    const OPEN: &str = "Открыть настройки";
    // вызов заносит программу в список в настройках (и в первый раз показывает системный запрос)
    unsafe { CGRequestScreenCaptureAccess() };
    let answer = rfd::MessageDialog::new()
        .set_title("Нужно разрешение на запись экрана")
        .set_description(
            "Без него macOS отдаёт снимок без окон. Включите Screenshotter в Настройках → \
             Конфиденциальность и безопасность → Запись экрана и сделайте снимок ещё раз.",
        )
        .set_buttons(rfd::MessageButtons::OkCancelCustom(OPEN.into(), "Отмена".into()))
        .show();
    if matches!(&answer, rfd::MessageDialogResult::Custom(s) if s == OPEN)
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

/// Запись видео держится на системной записи в файл, а она появилась в macOS 15.
pub fn video_supported() -> bool {
    objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= 15
}

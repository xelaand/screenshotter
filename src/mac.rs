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

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(obj: *const c_void);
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
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const SCREEN_SAVER_LEVEL: isize = 1000; // NSScreenSaverWindowLevel
    // во всех Space | не ездит при их смене | можно поверх чужого полноэкранного окна
    const BEHAVIOR: usize = 1 << 0 | 1 << 4 | 1 << 8;

    let Ok(handle) = w.window_handle() else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    unsafe {
        let view = h.ns_view.as_ptr() as *mut AnyObject;
        let win: *mut AnyObject = msg_send![view, window];
        if win.is_null() {
            return;
        }
        let _: () = msg_send![win, setLevel: SCREEN_SAVER_LEVEL];
        let _: () = msg_send![win, setCollectionBehavior: BEHAVIOR];
        let _: () = msg_send![win, setHasShadow: false];
        let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
        let _: () = msg_send![win, makeKeyAndOrderFront: std::ptr::null::<AnyObject>()];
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

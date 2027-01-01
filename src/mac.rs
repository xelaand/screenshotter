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

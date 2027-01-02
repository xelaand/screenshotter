// Системная миниатюра видео на Windows — та же, что в Проводнике.

use std::{ffi::c_void, path::Path};

use image::RgbaImage;
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
            DeleteObject, GetDIBits, GetObjectW, HBITMAP,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
        UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY},
    },
    core::HSTRING,
};

/// Миниатюра не больше `side` по большей стороне; `None` — система её не дала.
pub fn video_thumb(path: &Path, side: u32) -> Option<RgbaImage> {
    unsafe {
        // COM нужен в каждом потоке; повторный вызов в том же потоке безвреден
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let size = SIZE { cx: side as i32, cy: side as i32 };
        let bitmap = factory.GetImage(size, SIIGBF_THUMBNAILONLY).ok()?;
        let img = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        img
    }
}

/// Пиксели картинки Windows: строки сверху вниз, BGRA → RGBA.
unsafe fn pixels(bitmap: HBITMAP) -> Option<RgbaImage> {
    unsafe {
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut BITMAP as *mut c_void),
        );
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if got == 0 || w <= 0 || h <= 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // отрицательная высота — строки сверху вниз
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, bitmap, 0, h as u32, Some(buf.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        if lines == 0 {
            return None;
        }
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255; // кадр видео непрозрачен, а альфа в таких картинках бывает нулевой
        }
        RgbaImage::from_raw(w as u32, h as u32, buf)
    }
}

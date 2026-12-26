//! Pictures of icon-font characters, for menus.

use windows::{core::*, Win32::{Foundation::*, Graphics::Gdi::*}};

/// A character of the icon font on a transparent square.
pub fn bitmap(glyph: &str, size: i32, rgb: u32) -> Option<HBITMAP> {
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        let face = if crate::ui::font_exists(w!("Segoe Fluent Icons")) { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
        // Without ClearType, so that each pixel only says how much of it is covered.
        let font = CreateFontW(-size, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, face);
        let old = (SelectObject(dc, bmp.into()), SelectObject(dc, font.into()));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xffffff));
        let mut text: Vec<u16> = glyph.encode_utf16().collect();
        DrawTextW(dc, &mut text, &mut RECT { left: 0, top: 0, right: size, bottom: size }, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP);
        let _ = GdiFlush();
        for p in std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize) {
            let cover = *p & 0xff;
            let part = |shift: u32| (rgb >> shift & 0xff) * cover / 255 << shift;
            *p = cover << 24 | part(16) | part(8) | part(0);
        }
        SelectObject(dc, old.0);
        SelectObject(dc, old.1);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        Some(bmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glyph_covers_some_of_its_square() {
        let bmp = bitmap("\u{E713}", 16, 0xff8000).unwrap();
        let mut d = DIBSECTION::default();
        let pixels = unsafe {
            GetObjectW(bmp.into(), size_of::<DIBSECTION>() as i32, Some(&mut d as *mut _ as _));
            std::slice::from_raw_parts(d.dsBm.bmBits as *const u32, 256).to_vec()
        };
        let covered = pixels.iter().filter(|p| **p >> 24 > 0).count();
        assert!((20..230).contains(&covered), "{covered}");
        assert!(pixels.iter().all(|p| p >> 16 & 0xff <= p >> 24 && p & 0xff == 0));
        unsafe { let _ = DeleteObject(bmp.into()); }
    }
}

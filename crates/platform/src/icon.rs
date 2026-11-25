//! The icon of a program, as pixels. Only Windows has one to give: there it
//! comes from the `.exe`, `.dll` or `.ico` the way Explorer shows it.

use std::path::Path;

/// An icon as RGBA pixels (alpha not premultiplied), row by row from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Icon number `index` of `file` at about `size` pixels, or `None` when the
/// file has no icon (or this is not Windows). A negative `index` is the
/// resource id, as in a shortcut's icon location.
pub fn extract(file: &Path, index: i32, size: u32) -> Option<IconImage> {
    #[cfg(windows)]
    {
        windows_impl::extract(file, index, size)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, index, size);
        None
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::mem;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO};

    use super::IconImage;

    /// `MAX_PATH`: the file name `PrivateExtractIconsW` reads has no length of its own.
    const MAX_PATH: usize = 260;

    pub(super) fn extract(file: &Path, index: i32, size: u32) -> Option<IconImage> {
        let size = i32::try_from(size).ok().filter(|size| *size > 0)?;
        let mut name: Vec<u16> = file.as_os_str().encode_wide().collect();
        if name.len() >= MAX_PATH || name.contains(&0) {
            return None;
        }
        name.push(0);
        let mut icon: HICON = ptr::null_mut();
        // SAFETY: `name` ends with a NUL; `icon` has room for the one icon asked for and no id is asked for.
        let made = unsafe { PrivateExtractIconsW(name.as_ptr(), index, size, size, &mut icon, ptr::null_mut(), 1, 0) };
        if made == 0 || made == u32::MAX || icon.is_null() {
            return None;
        }
        let image = pixels(icon);
        // SAFETY: the icon made above, not used after this.
        unsafe { DestroyIcon(icon) };
        image
    }

    fn pixels(icon: HICON) -> Option<IconImage> {
        // SAFETY: `ICONINFO` is plain data; `GetIconInfo` fills it for a valid icon.
        let mut info: ICONINFO = unsafe { mem::zeroed() };
        if unsafe { GetIconInfo(icon, &mut info) } == 0 {
            return None;
        }
        let image = read_icon(&info);
        // SAFETY: the bitmaps `GetIconInfo` made are ours to delete.
        unsafe {
            if !info.hbmColor.is_null() {
                DeleteObject(info.hbmColor);
            }
            if !info.hbmMask.is_null() {
                DeleteObject(info.hbmMask);
            }
        }
        image
    }

    fn read_icon(info: &ICONINFO) -> Option<IconImage> {
        // A monochrome icon has no color bitmap; none of today's programs ship one.
        if info.hbmColor.is_null() {
            return None;
        }
        // SAFETY: `BITMAP` is plain data, `GetObjectW` fills it for a bitmap handle.
        let mut bitmap: BITMAP = unsafe { mem::zeroed() };
        let got = unsafe { GetObjectW(info.hbmColor, mem::size_of::<BITMAP>() as i32, ptr::from_mut(&mut bitmap).cast::<c_void>()) };
        if got == 0 || bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0 {
            return None;
        }
        let (width, height) = (bitmap.bmWidth as u32, bitmap.bmHeight as u32);
        let mut bgra = device_independent_bits(info.hbmColor, width, height)?;
        // Icons from before alpha channels have none: their mask says what is see-through.
        if bgra.chunks(4).all(|pixel| pixel[3] == 0) {
            let mask = (!info.hbmMask.is_null()).then(|| device_independent_bits(info.hbmMask, width, height)).flatten();
            for (index, pixel) in bgra.chunks_mut(4).enumerate() {
                let transparent = mask.as_ref().is_some_and(|mask| mask[index * 4] != 0);
                pixel[3] = if transparent { 0 } else { 255 };
            }
        }
        for pixel in bgra.chunks_mut(4) {
            pixel.swap(0, 2);
        }
        Some(IconImage { width, height, rgba: bgra })
    }

    /// The bitmap as 32-bit BGRA rows from the top.
    fn device_independent_bits(bitmap: *mut c_void, width: u32, height: u32) -> Option<Vec<u8>> {
        // SAFETY: plain data, filled below before it is read.
        let mut header: BITMAPINFO = unsafe { mem::zeroed() };
        header.bmiHeader = BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width).ok()?,
            biHeight: -i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits = vec![0u8; usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?.checked_mul(4)?];
        // SAFETY: `bits` holds `height` rows of `width` 32-bit pixels, as the header says; the screen DC is released.
        let lines = unsafe {
            let dc = GetDC(ptr::null_mut());
            let lines = GetDIBits(dc, bitmap, 0, height, bits.as_mut_ptr().cast::<c_void>(), &mut header, DIB_RGB_COLORS);
            ReleaseDC(ptr::null_mut(), dc);
            lines
        };
        (lines != 0).then_some(bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_has_no_icon() {
        assert_eq!(extract(Path::new("/no/such/program.exe"), 0, 32), None);
    }
}

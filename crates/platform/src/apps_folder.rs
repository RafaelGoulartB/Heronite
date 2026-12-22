//! What Windows' Start menu lists under "All apps" (`shell:AppsFolder`) and
//! the picture the shell shows for a program.

use std::ffi::c_void;
use std::io;
use std::mem;

use windows::core::HSTRING;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::Com::{CoTaskMemFree, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIGDN, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY,
};

use crate::com::Com;

/// The shell's folder of every app, and the start of an app's address in it.
pub const FOLDER: &str = "shell:AppsFolder";

/// An app of the Start menu that comes from a package (Microsoft Store).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackagedApp {
    /// `<package family>!<application>`.
    pub id: String,
    /// As the Start menu shows it, in the user's language.
    pub name: String,
}

/// Straight-alpha RGBA pixels, row by row from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn com() -> Com {
    Com::init(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
}

/// The packaged apps the Start menu lists: a package's background parts and
/// frameworks, which it leaves out, are not among them.
pub fn packaged() -> io::Result<Vec<PackagedApp>> {
    let _com = com();
    let mut out = Vec::new();
    // SAFETY: COM is initialized on this thread for the whole block, and the slots outlive the calls that fill them.
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(FOLDER), None).map_err(io::Error::other)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems).map_err(io::Error::other)?;
        loop {
            let mut slot = [None];
            let mut got = 0;
            if items.Next(&mut slot, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = slot[0].take() else { break };
            let (Some(id), Some(name)) = (text(&item, SIGDN_PARENTRELATIVEPARSING), text(&item, SIGDN_NORMALDISPLAY)) else { continue };
            // A desktop program's id is its path or a name of its own; only a package's has the `!`.
            if id.contains('!') && !id.contains(['\\', '/']) {
                out.push(PackagedApp { id, name });
            }
        }
    }
    Ok(out)
}

/// # Safety
/// COM is initialized on this thread.
unsafe fn text(item: &IShellItem, form: SIGDN) -> Option<String> {
    let raw = item.GetDisplayName(form).ok()?;
    let text = raw.to_string().ok();
    CoTaskMemFree(Some(raw.0.cast::<c_void>()));
    text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// The picture Explorer shows for `item` (the path of a program or shortcut,
/// or `shell:AppsFolder\<id>`), `size` pixels at most, without the empty
/// border small icons get.
pub fn picture(item: &str, size: i32) -> Option<Picture> {
    let _com = com();
    // SAFETY: COM is initialized on this thread for the whole block; the bitmap is ours to delete, once.
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(item), None).ok()?;
        let bitmap = factory.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let picture = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        picture.and_then(trimmed)
    }
}

/// # Safety
/// `bitmap` is a valid bitmap.
unsafe fn pixels(bitmap: HBITMAP) -> Option<Picture> {
    let mut info = BITMAP::default();
    let filled = GetObjectW(bitmap.into(), mem::size_of::<BITMAP>() as i32, Some(std::ptr::from_mut(&mut info).cast::<c_void>()));
    if filled == 0 || info.bmWidth <= 0 || info.bmHeight <= 0 {
        return None;
    }
    let (width, height) = (info.bmWidth as u32, info.bmHeight as u32);
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: info.bmWidth,
            // Negative: rows from the top.
            biHeight: -info.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = vec![0u8; width as usize * height as usize * 4];
    let dc = GetDC(None);
    let lines = GetDIBits(dc, bitmap, 0, height, Some(bits.as_mut_ptr().cast::<c_void>()), &mut header, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if lines == 0 {
        return None;
    }
    // An icon from before alpha channels says nothing of what is see-through.
    let opaque = bits.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in bits.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        match p[3] {
            _ if opaque => p[3] = 255,
            0 | 255 => {}
            a => p[..3].iter_mut().for_each(|c| *c = (u32::from(*c) * 255 / u32::from(a)).min(255) as u8),
        }
    }
    Some(Picture { width, height, rgba: bits })
}

/// The shell draws an icon with no large version in the middle of a faint
/// frame: nothing fainter than this is part of the icon.
const FAINT: u8 = 110;

/// The part of `picture` that is drawn, centred in a square; `None` when
/// nothing is.
fn trimmed(picture: Picture) -> Option<Picture> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let drawn = |x: usize, y: usize| picture.rgba[(y * w + x) * 4 + 3] > FAINT;
    let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| drawn(x, y))).collect();
    let cols: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| drawn(x, y))).collect();
    let (top, bottom, left, right) = (*rows.first()?, *rows.last()?, *cols.first()?, *cols.last()?);
    let (cw, ch) = (right - left + 1, bottom - top + 1);
    let side = cw.max(ch);
    let (dx, dy) = ((side - cw) / 2, (side - ch) / 2);
    let mut rgba = vec![0u8; side * side * 4];
    for y in 0..ch {
        let from = ((top + y) * w + left) * 4;
        let to = ((dy + y) * side + dx) * 4;
        rgba[to..to + cw * 4].copy_from_slice(&picture.rgba[from..from + cw * 4]);
    }
    Some(Picture { width: side as u32, height: side as u32, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_empty_border_goes_and_the_rest_is_centred_in_a_square() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        // The frame around a small icon.
        for i in 0..8 {
            rgba[i * 4 + 3] = 77;
            rgba[i * 8 * 4 + 3] = 77;
        }
        for x in 2..6 {
            rgba[(3 * 8 + x) * 4..][..4].copy_from_slice(&[9, 9, 9, 255]);
        }
        let out = trimmed(Picture { width: 8, height: 8, rgba }).unwrap();
        assert_eq!((out.width, out.height), (4, 4));
        let row = |y: usize| out.rgba[y * 16..][..16].chunks(4).all(|p| p[3] == 255);
        assert_eq!([row(0), row(1), row(2), row(3)], [false, true, false, false]);
        assert_eq!(trimmed(Picture { width: 2, height: 2, rgba: vec![0; 16] }), None);
    }

    #[test]
    fn a_program_of_windows_has_a_picture_and_a_missing_one_has_none() {
        let root = std::env::var("SystemRoot").unwrap();
        let picture = picture(&format!(r"{root}\explorer.exe"), 256).unwrap();
        assert!(picture.width >= 32 && picture.width == picture.height);
        assert!(super::picture(r"C:\no\such\program.exe", 256).is_none());
    }
}

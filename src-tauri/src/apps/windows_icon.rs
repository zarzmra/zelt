//! Reads the icon Explorer shows for a file, as RGBA pixels.

use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

/// Icons the shell returns are 32 or 48 px; anything far larger is refused.
const MAX_SIDE: i32 = 256;

/// Width, height and straight-alpha RGBA rows, top row first.
pub fn rgba(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated, `info` has the size passed, and COM is
    // released only if this call initialized it.
    unsafe {
        // Resolving a shortcut needs COM on the calling thread.
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut info: SHFILEINFOW = zeroed();
        let found = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        let pixels = if found != 0 && !info.hIcon.is_null() {
            let pixels = icon_pixels(info.hIcon);
            DestroyIcon(info.hIcon);
            pixels
        } else {
            None
        };
        if com >= 0 {
            CoUninitialize();
        }
        pixels
    }
}

/// # Safety
/// `icon` must be a valid icon handle.
unsafe fn icon_pixels(icon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    let mut info: ICONINFO = zeroed();
    if GetIconInfo(icon, &mut info) == 0 {
        return None;
    }
    // `GetIconInfo` hands over both bitmaps; they are deleted below.
    let pixels = colored_pixels(info.hbmColor, info.hbmMask);
    for bitmap in [info.hbmColor, info.hbmMask] {
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
    }
    pixels
}

/// # Safety
/// The handles must be null or valid bitmaps.
unsafe fn colored_pixels(color: HBITMAP, mask: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    if color.is_null() {
        return None; // Monochrome icon: use the badge.
    }
    let mut bitmap: BITMAP = zeroed();
    if GetObjectW(color, size_of::<BITMAP>() as i32, (&mut bitmap as *mut BITMAP).cast()) == 0 {
        return None;
    }
    let (width, height) = (bitmap.bmWidth, bitmap.bmHeight);
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let mut pixels = bits(color, width, height)?;
    // Old icons carry no alpha channel; their transparency is in the mask.
    if pixels.chunks_exact(4).all(|p| p[3] == 0) {
        let mask = bits(mask, width, height)?;
        for (pixel, masked) in pixels.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
            pixel[3] = if masked[0] == 0 { 255 } else { 0 };
        }
    }
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2); // BGRA to RGBA
    }
    Some((width as u32, height as u32, pixels))
}

/// # Safety
/// `bitmap` must be null or a valid bitmap of at least `width` by `height`.
unsafe fn bits(bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u8>> {
    if bitmap.is_null() {
        return None;
    }
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height; // Top-down.
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let screen = GetDC(null_mut());
    let lines = GetDIBits(
        screen,
        bitmap,
        0,
        height as u32,
        pixels.as_mut_ptr().cast(),
        &mut info,
        DIB_RGB_COLORS,
    );
    ReleaseDC(null_mut(), screen);
    (lines == height).then_some(pixels)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_executable_has_an_opaque_icon() {
        let exe = std::env::current_exe().unwrap();
        let (width, height, pixels) = super::rgba(&exe).expect("shell icon");
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        assert!(pixels.chunks_exact(4).any(|p| p[3] != 0));
    }
}

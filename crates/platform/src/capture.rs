//! 窗口截图：把窗口内容编码为 PNG，供“分享截图”复制到剪贴板。
//!
//! Windows 使用 `PrintWindow` 让窗口自己绘制内容，不会把遮挡它的其他窗口拍进去；
//! 若系统拒绝（部分合成/驱动组合），退回屏幕 `BitBlt`。圆角外的像素用窗口底色填充，
//! 使分享出去的图片与窗口外观一致，不会出现白色边角。其他平台明确返回不支持。

use crate::{Error, Result};
use raw_window_handle::WindowHandle;

#[cfg(target_os = "macos")]
mod macos;

/// 捕获窗口内容并返回 PNG 字节。`corner_radius` 为物理像素的四角半径，
/// `corner` 为圆角外填充的窗口底色（RGB）。
pub fn window_png(
    handle: WindowHandle<'_>,
    corner_radius: u32,
    corner: [u8; 3],
) -> Result<Vec<u8>> {
    #[cfg(windows)]
    {
        windows_png(handle, corner_radius, corner)
    }
    #[cfg(target_os = "macos")]
    {
        let raw_window_handle::RawWindowHandle::AppKit(raw) = handle.as_raw() else {
            return Err(Error::InvalidWindow("expected an AppKit NSView".into()));
        };
        macos::window_png(raw.ns_view, corner_radius, corner)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (handle, corner_radius, corner);
        Err(Error::unsupported("window content capture"))
    }
}

/// 把 PNG 图片放入剪贴板。Windows 同时提供 `CF_DIB`（兼容画图、Office 等经典程序）
/// 和 `PNG` 格式（现代程序保留透明圆角）；`opaque` 是 DIB 中透明像素的合成底色。
pub fn copy_png_to_clipboard(png: &[u8], opaque: [u8; 3]) -> Result<()> {
    #[cfg(windows)]
    {
        windows_copy_clipboard(png, opaque)
    }
    #[cfg(not(windows))]
    {
        let _ = (png, opaque);
        Err(Error::unsupported("image clipboard"))
    }
}

#[cfg(windows)]
fn windows_copy_clipboard(png: &[u8], opaque: [u8; 3]) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{GlobalFree, HANDLE, HWND},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
    };

    // CF_DIB 是稳定的剪贴板格式号；windows-sys 把它放在 Ole feature 下，
    // 为一张截图引入整个 OLE 过重。
    const CF_DIB: u32 = 8;

    let rgba = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|error| Error::native("decode capture PNG", error))?
        .to_rgba8();
    let (width, height) = rgba.dimensions();
    let stride = width as usize * 4;
    let header = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>();
    let dib_size = header + stride * height as usize;

    // SAFETY: 所有 HGLOBAL 在本函数内创建；成功交给剪贴板后由系统拥有，
    // 失败路径显式释放；没有跨调用保留的指针。
    unsafe {
        let dib = GlobalAlloc(GMEM_MOVEABLE, dib_size);
        if dib.is_null() {
            return Err(Error::native(
                "allocate clipboard DIB",
                "GlobalAlloc failed",
            ));
        }
        let dib_ptr = GlobalLock(dib) as *mut u8;
        if dib_ptr.is_null() {
            GlobalFree(dib);
            return Err(Error::native("lock clipboard DIB", "GlobalLock failed"));
        }
        let header_ptr = dib_ptr.cast::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>();
        *header_ptr = windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER {
            biSize: header as u32,
            biWidth: width as i32,
            // CF_DIB 使用自下而上的行序。
            biHeight: height as i32,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: windows_sys::Win32::Graphics::Gdi::BI_RGB,
            ..std::mem::zeroed()
        };
        let pixels = dib_ptr.add(header);
        for row in 0..height as usize {
            let source_row = height as usize - 1 - row;
            for column in 0..width as usize {
                let source = &rgba.as_raw()[(source_row * width as usize + column) * 4..][..4];
                let alpha = u32::from(source[3]);
                let blend = |channel: u8, base: u8| -> u8 {
                    ((u32::from(channel) * alpha + u32::from(base) * (255 - alpha)) / 255) as u8
                };
                let target = pixels.add(row * stride + column * 4);
                *target = blend(source[2], opaque[2]);
                *target.add(1) = blend(source[1], opaque[1]);
                *target.add(2) = blend(source[0], opaque[0]);
                *target.add(3) = 255;
            }
        }
        GlobalUnlock(dib);

        // PNG 条目单独分配，现代程序据此保留透明圆角。
        let png_block = GlobalAlloc(GMEM_MOVEABLE, png.len());
        let png_ptr = if png_block.is_null() {
            std::ptr::null_mut()
        } else {
            let pointer = GlobalLock(png_block) as *mut u8;
            if pointer.is_null() {
                GlobalFree(png_block);
                std::ptr::null_mut()
            } else {
                std::ptr::copy_nonoverlapping(png.as_ptr(), pointer, png.len());
                GlobalUnlock(png_block);
                png_block
            }
        };

        if OpenClipboard(std::ptr::null_mut() as HWND) == 0 {
            GlobalFree(dib);
            if !png_ptr.is_null() {
                GlobalFree(png_ptr);
            }
            return Err(Error::native("open clipboard", "OpenClipboard failed"));
        }
        let mut ok = EmptyClipboard() != 0;
        if ok {
            let stored = SetClipboardData(CF_DIB, dib as HANDLE);
            ok = !stored.is_null();
            if !ok {
                GlobalFree(dib);
            }
        } else {
            GlobalFree(dib);
        }
        if !png_ptr.is_null() {
            let format = register_png_format();
            if ok && format != 0 && SetClipboardData(format, png_ptr as HANDLE).is_null() {
                GlobalFree(png_ptr);
            }
        }
        CloseClipboard();
        if !ok {
            return Err(Error::native(
                "write clipboard DIB",
                "SetClipboardData failed",
            ));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn register_png_format() -> u32 {
    // SAFETY: 传入合法的 NUL 结尾宽字符字面量，函数只读取它。
    unsafe {
        windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW(wide_png().as_ptr())
    }
}

#[cfg(windows)]
fn wide_png() -> [u16; 4] {
    // "PNG" 加上 NUL 终止符。
    [b'P' as u16, b'N' as u16, b'G' as u16, 0]
}

#[cfg(windows)]
fn windows_png(handle: WindowHandle<'_>, corner_radius: u32, corner: [u8; 3]) -> Result<Vec<u8>> {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap,
            CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HDC,
            ReleaseDC, SRCCOPY, SelectObject,
        },
        UI::WindowsAndMessaging::GetWindowRect,
    };

    // windows-sys 把 PrintWindow 放在 Storage::Xps 模块下，这里按 Win32 文档
    // 声明同一链接符号，避免为一张截图引入整个 XPS feature。
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> i32;
    }
    const PW_RENDERFULLCONTENT: u32 = 0x2;

    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        return Err(Error::InvalidWindow("expected a Win32 HWND".into()));
    };
    let hwnd = raw.hwnd.get() as HWND;
    let mut rect = RECT::default();
    // SAFETY: 只读取本进程提供且仍被 WindowHandle 借用保证存活的 HWND。
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return Err(Error::io(
            "read window rect",
            std::io::Error::last_os_error(),
        ));
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return Err(Error::invalid("capture bounds", "window has no area"));
    }

    // SAFETY: 所有句柄都在本函数内创建并在末尾释放；GDI 调用只写入本地缓冲区，
    // 不跨函数保留指针；HWND 由借用保证存活。
    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return Err(Error::native("acquire screen device context", "null HDC"));
        }
        let memory_dc = CreateCompatibleDC(screen_dc);
        let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
        if memory_dc.is_null() || bitmap.is_null() {
            if !memory_dc.is_null() {
                DeleteDC(memory_dc);
            }
            if !bitmap.is_null() {
                DeleteObject(bitmap as _);
            }
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err(Error::native(
                "allocate capture surface",
                "GDI allocation failed",
            ));
        }
        let previous = SelectObject(memory_dc, bitmap as _);
        let mut captured = PrintWindow(hwnd, memory_dc, PW_RENDERFULLCONTENT) != 0;
        if !captured {
            captured = BitBlt(
                memory_dc, 0, 0, width, height, screen_dc, rect.left, rect.top, SRCCOPY,
            ) != 0;
        }

        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // 负高度得到自上而下的行序，与 RGBA 缓冲一致。
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let rows = GetDIBits(
            memory_dc,
            bitmap,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(memory_dc, previous);
        DeleteObject(bitmap as _);
        DeleteDC(memory_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
        if !captured || rows != height {
            return Err(Error::native(
                "capture window pixels",
                format!("PrintWindow/BitBlt failed and GetDIBits returned {rows} of {height} rows"),
            ));
        }

        // DIB 是 BGRA；转换成 RGBA。圆角外的像素用窗口底色填充，与屏幕上
        // DWM 圆角被裁掉的区域保持一致，复制出来的图片不会出现白角。
        let radius = corner_radius.min(u32::from(u16::MAX)) as f32;
        let mut rgba = vec![0u8; pixels.len()];
        for y in 0..height as u32 {
            for x in 0..width as u32 {
                let index = ((y * width as u32 + x) * 4) as usize;
                let coverage = corner_coverage(x, y, width as u32, height as u32, radius);
                let blend = |channel: u8, back: u8| -> u8 {
                    (f32::from(channel) * coverage + f32::from(back) * (1. - coverage))
                        .round()
                        .clamp(0., 255.) as u8
                };
                rgba[index] = blend(pixels[index + 2], corner[0]);
                rgba[index + 1] = blend(pixels[index + 1], corner[1]);
                rgba[index + 2] = blend(pixels[index], corner[2]);
                rgba[index + 3] = 255;
            }
        }
        let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
            .ok_or_else(|| Error::native("build capture image", "buffer size mismatch"))?;
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|error| Error::native("encode capture PNG", error))?;
        Ok(png)
    }
}

/// 单个像素在圆角矩形内的覆盖度（0..=1），只影响四个角附近 1px 抗锯齿带。
#[cfg(windows)]
fn corner_coverage(x: u32, y: u32, width: u32, height: u32, radius: f32) -> f32 {
    if radius <= 0. {
        return 1.;
    }
    let px = x as f32 + 0.5;
    let py = y as f32 + 0.5;
    let right = width as f32 - radius;
    let bottom = height as f32 - radius;
    let corners = [
        (px < radius && py < radius).then_some((radius, radius)),
        (px > right && py < radius).then_some((right, radius)),
        (px < radius && py > bottom).then_some((radius, bottom)),
        (px > right && py > bottom).then_some((right, bottom)),
    ];
    corners
        .into_iter()
        .flatten()
        .map(|(cx, cy)| radius - ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() + 0.5)
        .fold(1.0_f32, f32::min)
        .clamp(0., 1.)
}

#[cfg(all(test, windows))]
mod tests {
    use super::corner_coverage;

    #[test]
    fn corner_coverage_is_opaque_inside_and_clear_outside_the_radius() {
        // 8×8 圆角、8px 半径：左上角外角完全不覆盖，内侧像素完全覆盖。
        assert_eq!(corner_coverage(0, 0, 100, 100, 8.), 0.);
        assert_eq!(corner_coverage(8, 8, 100, 100, 8.), 1.);
        assert_eq!(corner_coverage(50, 50, 100, 100, 8.), 1.);
        // 圆弧上的像素是部分覆盖，桌面/窗口边缘因此有抗锯齿过渡。
        let edge = corner_coverage(2, 2, 100, 100, 8.);
        assert!(edge > 0. && edge < 1., "{edge}");
        // 半径 0 时不裁角。
        assert_eq!(corner_coverage(0, 0, 100, 100, 0.), 1.);
    }
}

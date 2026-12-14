//! macOS 窗口截图：让窗口自己把内容画进离屏 bitmap，不依赖屏幕可见性。
//!
//! 路径与 Windows 的 `PrintWindow` 对齐：直接问 AppKit 要窗口的
//! `bitmapImageRepForCachingDisplayInRect:`，再 `cacheDisplayInRect:` 渲染。
//! 这条路径不要求屏幕录制权限，也不会把遮挡窗口拍进去。
//!
//! 该路径被系统或窗口类型拒绝时如实返回错误，不偷偷改成整屏截图——否则会把
//! 遮挡在前的其他窗口一起分享出去。

use crate::{Error, Result};
use objc2::AnyThread as _;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSDeviceRGBColorSpace, NSView};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{NSDictionary, NSInteger};
use std::{ffi::c_void, ptr::NonNull};

/// 当前进程是否已获得屏幕录制权限。缓存绘制路径不需要它，保留供诊断日志判断
/// 系统是否还会允许更宽泛的抓取方式。
#[allow(dead_code)]
pub fn screen_capture_supported() -> bool {
    // 只查询授权状态，没有副作用。
    CGPreflightScreenCaptureAccess()
}

/// 只使用 AppKit 的缓存绘制，因此不需要“屏幕录制”权限，也不会把遮挡窗口拍进去。
/// 该路径返回空图像时直接报错，而不是偷偷改成整屏截图。
pub(super) fn window_png(
    view: NonNull<c_void>,
    corner_radius: u32,
    corner: [u8; 3],
) -> Result<Vec<u8>> {
    // SAFETY: 上层调用方在主线程内持有仍然存活的 NSView 指针。
    let view = unsafe { view.cast::<NSView>().as_ref() };
    let (width, height, rgba) = cached_display(view).ok_or_else(|| {
        Error::native("capture window content", "窗口尚未完成绘制，无法缓存为图片")
    })?;
    encode_png(width, height, &rgba, corner_radius, corner)
}

/// 让视图把当前外观渲染进自带的 bitmap。返回 RGBA 与逻辑像素尺寸。
fn cached_display(view: &NSView) -> Option<(NSInteger, NSInteger, Vec<u8>)> {
    let bounds = view.bounds();
    let width = bounds.size.width.round() as NSInteger;
    let height = bounds.size.height.round() as NSInteger;
    if width <= 0 || height <= 0 {
        return None;
    }
    // bounds 是视图自身的有效区域；方法返回新的 rep 或 nil。
    let rep = view.bitmapImageRepForCachingDisplayInRect(bounds)?;
    // rep 与 bounds 均有效，渲染在调用者（主线程）执行。
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let rgba = pixels(&rep)?;
    Some((
        rep.pixelsWide() as NSInteger,
        rep.pixelsHigh() as NSInteger,
        rgba,
    ))
}

/// 把 NSBitmapImageRep 的像素统一成 RGBA。常见布局是 8 位 4 通道、RGBA 或 ARGB。
fn pixels(rep: &NSBitmapImageRep) -> Option<Vec<u8>> {
    // 调用方保证 rep 已成功渲染；以下访问都在 rep 存活期内。
    let width = rep.pixelsWide();
    let height = rep.pixelsHigh();
    if width <= 0 || height <= 0 {
        return None;
    }
    let row_bytes = rep.bytesPerRow().max(0) as usize;
    let bytes_per_pixel = (rep.bitsPerPixel() / 8).max(0) as usize;
    // SAFETY: bitmapData 由 rep 拥有，长度至少是 bytesPerRow × height。
    let data = unsafe { std::slice::from_raw_parts(rep.bitmapData(), row_bytes * height as usize) };
    if bytes_per_pixel != 4 || row_bytes < width as usize * bytes_per_pixel {
        return None;
    }
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    // RGBA 通道顺序由 AppKit 保证，只有 alphaFirst 的预乘格式需要换位。
    let alpha_first = !rep.isPlanar() && rep.samplesPerPixel() == 4;
    for y in 0..height as usize {
        for x in 0..width as usize {
            let source = y * row_bytes + x * bytes_per_pixel;
            let target = (y * width as usize + x) * 4;
            let channel = |offset: usize| data.get(source + offset).copied().unwrap_or(0);
            if alpha_first {
                rgba[target] = channel(1);
                rgba[target + 1] = channel(2);
                rgba[target + 2] = channel(3);
                rgba[target + 3] = channel(0);
            } else {
                rgba[target] = channel(0);
                rgba[target + 1] = channel(1);
                rgba[target + 2] = channel(2);
                rgba[target + 3] = channel(3);
            }
        }
    }
    Some(rgba)
}

/// 把 RGBA 像素编码成 PNG；圆角外的像素填充窗口底色。
fn encode_png(
    width: NSInteger,
    height: NSInteger,
    rgba: &[u8],
    corner_radius: u32,
    corner: [u8; 3],
) -> Result<Vec<u8>> {
    let (width, height) = (width as usize, height as usize);
    if width == 0 || height == 0 || rgba.len() != width * height * 4 {
        return Err(Error::native("build capture image", "buffer size mismatch"));
    }
    let radius = corner_radius as f32;
    let mut pixels = rgba.to_vec();
    for y in 0..height {
        for x in 0..width {
            let coverage = corner_coverage(x as u32, y as u32, width as u32, height as u32, radius);
            let index = (y * width + x) * 4;
            for (channel, base) in corner.into_iter().enumerate() {
                let blended =
                    pixels[index + channel] as f32 * coverage + base as f32 * (1. - coverage);
                pixels[index + channel] = blended.round().clamp(0., 255.) as u8;
            }
            pixels[index + 3] = 255;
        }
    }
    // SAFETY: 这是 NSBitmapImageRep 文档中的 32 位 RGBA 配置；planes 传空指针
    // 表示由 AppKit 分配像素缓冲，随后由本函数完整填充。
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as NSInteger,
            height as NSInteger,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (width * 4) as NSInteger,
            32,
        )
    }
    .ok_or_else(|| Error::native("encode capture PNG", "NSBitmapImageRep 初始化失败"))?;
    // SAFETY: rep 的 bitmap 由 AppKit 分配，尺寸为上一步给出的 width × height × 4。
    unsafe {
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), rep.bitmapData(), pixels.len());
    }
    // SAFETY: rep 已完成填充；PNG 编码不依赖外部状态。
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or_else(|| Error::native("encode capture PNG", "PNG 编码返回空"))?;
    Ok(data.to_vec())
}

/// 单个像素在圆角矩形内的覆盖度（0..=1），只影响四个角附近 1px 抗锯齿带。
pub(super) fn corner_coverage(x: u32, y: u32, width: u32, height: u32, radius: f32) -> f32 {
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

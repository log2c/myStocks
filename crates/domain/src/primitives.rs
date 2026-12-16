use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// 与界面框架无关的非预乘 sRGB 颜色；透明度 `0` 完全透明，`255` 完全不透明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// 解析 `#RGB`、`#RRGGBB` 或兼容旧 QColor 的 `#AARRGGBB`。
    pub fn parse_hex(raw: &str) -> Result<Self, ColorError> {
        let value = raw.trim().strip_prefix('#').ok_or(ColorError)?;
        if !value.is_ascii() || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ColorError);
        }
        let pair =
            |start: usize| u8::from_str_radix(&value[start..start + 2], 16).map_err(|_| ColorError);
        match value.len() {
            3 => {
                let mut channels = value
                    .bytes()
                    .map(|byte| (byte as char).to_digit(16).unwrap_or(0) as u8 * 17);
                Ok(Self::rgb(
                    channels.next().unwrap_or(0),
                    channels.next().unwrap_or(0),
                    channels.next().unwrap_or(0),
                ))
            }
            6 => Ok(Self::rgb(pair(0)?, pair(2)?, pair(4)?)),
            8 => Ok(Self::rgba(pair(2)?, pair(4)?, pair(6)?, pair(0)?)),
            _ => Err(ColorError),
        }
    }

    /// 兼容旧设置的 ARGB 十六进制表示。
    pub fn to_hex_argb(self) -> String {
        format!("#{:02x}{:02x}{:02x}{:02x}", self.a, self.r, self.g, self.b)
    }

    pub fn to_hex_rgb(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// 调整 HSV 的明度，保持色相、饱和度和透明度；与旧指示器亮暗规则一致。
    pub fn adjusted_value(self, delta: i16) -> Self {
        let maximum = self.r.max(self.g).max(self.b);
        let value = (i16::from(maximum) + delta).clamp(0, 255) as u8;
        if maximum == 0 {
            return Self::rgba(value, value, value, self.a);
        }
        let scale = f64::from(value) / f64::from(maximum);
        Self::rgba(
            (f64::from(self.r) * scale).round().clamp(0.0, 255.0) as u8,
            (f64::from(self.g) * scale).round().clamp(0.0, 255.0) as u8,
            (f64::from(self.b) * scale).round().clamp(0.0, 255.0) as u8,
            self.a,
        )
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::rgb(255, 255, 255)
    }
}

impl FromStr for Color {
    type Err = ColorError;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse_hex(raw)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex_argb())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("颜色必须是 #RGB、#RRGGBB 或 #AARRGGBB")]
pub struct ColorError;

/// 与平台窗口系统无关的逻辑像素矩形；宽或高为零表示未保存的位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }
}

pub const CHART_WINDOW_RATIO: (f32, f32) = (540., 391.);
pub const CHART_WINDOW_MIN_SIZE: (f32, f32) = (540., 391.);
pub const CHART_WINDOW_DEFAULT_SIZE: (f32, f32) = (810., 586.5);
/// The hover preview is 20% taller while keeping its original width.
pub const HOVER_CHART_SIZE: (f32, f32) = (540., 408.);

/// Content size in logical pixels. Preserve a valid width, derive height from
/// the chart ratio, then enforce the minimum. Invalid sizes use the default. Use the same
/// policy for configuration migration, GPUI restore, and saved window bounds.
pub fn normalize_chart_window_size(width: f64, height: f64) -> (f64, f64) {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return (
            f64::from(CHART_WINDOW_DEFAULT_SIZE.0),
            f64::from(CHART_WINDOW_DEFAULT_SIZE.1),
        );
    }
    let width = width.clamp(f64::from(CHART_WINDOW_MIN_SIZE.0), f64::from(i32::MAX));
    let height = width * f64::from(CHART_WINDOW_RATIO.1) / f64::from(CHART_WINDOW_RATIO.0);
    (width, height)
}

/// Persisted integer bounds round only at the storage boundary (at most half a
/// logical pixel of ratio error); width-based normalization remains idempotent.
pub fn normalize_chart_window_rect(rect: Rect) -> Rect {
    if rect.is_empty() {
        return Rect::new(120, 120, 810, 587);
    }
    let (width, height) =
        normalize_chart_window_size(f64::from(rect.width), f64::from(rect.height));
    Rect::new(rect.x, rect.y, width.round() as i32, height.round() as i32)
}

/// 用于图表几何计算的浮点逻辑像素位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// 浮点矩形的右、下边界使用连续坐标，不带 Qt 整数矩形的减一规则。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlotRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PlotRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn right(self) -> f64 {
        self.x + self.width
    }
    pub fn bottom(self) -> f64 {
        self.y + self.height
    }
    pub fn is_empty(self) -> bool {
        !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
    }
}

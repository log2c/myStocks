//! 原生托盘、完整旧版菜单与可轮询事件。托盘对象须存活到应用退出。
use crate::{Error, Result, threading::MainThread};
use std::path::PathBuf;
#[cfg(any(target_os = "macos", windows))]
mod native;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayAction {
    ToggleWindow,
    TogglePrivacy,
    ToggleMarketBreadth,
    Settings,
    Reload,
    ResetPosition,
    OpenDataDirectory,
    OpenLogDirectory,
    OpenConfigDirectory,
    Quit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMouseButton {
    Left,
    Right,
    Middle,
}
#[derive(Debug, Clone, PartialEq)]
pub enum TrayEvent {
    Action(TrayAction),
    Click {
        button: TrayMouseButton,
        position: (f64, f64),
    },
    DoubleClick {
        button: TrayMouseButton,
        position: (f64, f64),
    },
}

#[derive(Debug, Clone, Default)]
pub enum TrayIconSource {
    /// 程序生成的内置图标，不依赖工作目录或外部资源。
    #[default]
    Default,
    /// PNG/ICO/JPEG；显式路径损坏或不可读时返回 Err。
    File(PathBuf),
    /// 依次查找 tray.png、icon.png、icon.ico；都不存在时使用内置图标并保留 warning。
    Resources(PathBuf),
    Rgba {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
    },
}

/// UI 可提供翻译；平台层不依赖 UI 国际化库。
#[derive(Debug, Clone)]
pub struct TrayLabels {
    pub show_window: String,
    pub hide_window: String,
    pub toggle_privacy: String,
    pub market_breadth: String,
    pub settings_group: String,
    pub settings: String,
    pub reset_position: String,
    pub reload: String,
    pub other: String,
    pub data_directory: String,
    pub log_directory: String,
    pub config_directory: String,
    pub quit: String,
}
impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            show_window: "显示悬浮窗".into(),
            hide_window: "隐藏悬浮窗".into(),
            toggle_privacy: "隐藏/恢复全部窗口".into(),
            market_breadth: "大盘详情".into(),
            settings_group: "设置".into(),
            settings: "打开设置…".into(),
            reset_position: "重置窗口位置".into(),
            reload: "重新加载数据".into(),
            other: "其他".into(),
            data_directory: "打开数据目录".into(),
            log_directory: "打开日志目录".into(),
            config_directory: "打开配置目录".into(),
            quit: "退出".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrayOptions {
    pub icon: TrayIconSource,
    pub tooltip: String,
    pub window_visible: bool,
    pub labels: TrayLabels,
    /// macOS 单色模板图标，随菜单栏深浅模式自动变色。
    pub icon_as_template: bool,
}
impl Default for TrayOptions {
    fn default() -> Self {
        Self {
            icon: TrayIconSource::Default,
            tooltip: "myStocks".into(),
            window_visible: true,
            labels: TrayLabels::default(),
            icon_as_template: cfg!(target_os = "macos"),
        }
    }
}

pub struct Tray {
    #[cfg(any(target_os = "macos", windows))]
    inner: native::Tray,
    thread: MainThread,
}
impl Tray {
    /// 必须在应用原生事件循环运行后、UI 主线程构造。进程只允许一个事件消费者。
    pub fn new(thread: &MainThread, options: TrayOptions) -> Result<Self> {
        thread.check("create system tray")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            Ok(Self {
                inner: native::Tray::new(options)?,
                thread: thread.clone(),
            })
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = options;
            Err(Error::unsupported("system tray"))
        }
    }
    pub fn try_recv(&mut self) -> Option<TrayEvent> {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.try_recv()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        None
    }
    pub fn drain(&mut self) -> Vec<TrayEvent> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }
    pub fn set_window_visible(&mut self, visible: bool) -> Result<()> {
        self.thread.check("update tray visibility label")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_window_visible(visible);
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = visible;
            Err(Error::unsupported("system tray"))
        }
    }
    pub fn set_tooltip(&self, tooltip: &str) -> Result<()> {
        self.thread.check("update tray tooltip")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_tooltip(tooltip)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = tooltip;
            Err(Error::unsupported("system tray"))
        }
    }
    pub fn set_icon(&mut self, source: TrayIconSource, as_template: bool) -> Result<()> {
        self.thread.check("update tray icon")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_icon(source, as_template)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (source, as_template);
            Err(Error::unsupported("system tray icon"))
        }
    }
    pub fn set_visible(&self, visible: bool) -> Result<()> {
        self.thread.check("set tray visibility")?;
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.set_visible(visible)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = visible;
            Err(Error::unsupported("system tray"))
        }
    }
    pub fn warnings(&self) -> &[String] {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.inner.warnings()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        &[]
    }
    /// Windows 使用托盘 balloon；macOS 使用系统通知中心，异步结果通过 ticket 获取。
    pub fn notify(
        &self,
        notification: &crate::system::Notification,
    ) -> Result<crate::system::NotificationTicket> {
        self.thread.check("send tray notification")?;
        #[cfg(windows)]
        {
            self.inner.notify(notification)
        }
        #[cfg(not(windows))]
        {
            crate::system::notify(&self.thread, notification)
        }
    }
}

/// 默认图标用纯像素绘制折线和底座，可用于无资源部署及测试。
pub fn default_icon_rgba() -> (Vec<u8>, u32, u32) {
    let width = 32_u32;
    let mut pixels = vec![0; (width * width * 4) as usize];
    let points = [(4_i32, 23_i32), (10, 16), (15, 20), (22, 10), (28, 5)];
    let mut paint = |x: i32, y: i32| {
        if (0..32).contains(&x) && (0..32).contains(&y) {
            let offset = ((y as u32 * width + x as u32) * 4) as usize;
            pixels[offset..offset + 4].copy_from_slice(&[220, 65, 65, 255]);
        }
    };
    for pair in points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let steps = (x1 - x0).abs().max((y1 - y0).abs());
        for step in 0..=steps {
            let x = x0 + (x1 - x0) * step / steps;
            let y = y0 + (y1 - y0) * step / steps;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    paint(x + dx, y + dy);
                }
            }
        }
    }
    for x in 4..29 {
        paint(x, 28);
        paint(x, 29);
    }
    (pixels, width, width)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn privacy_menu_label_is_generic_and_action_is_distinct() {
        assert_eq!(TrayLabels::default().toggle_privacy, "隐藏/恢复全部窗口");
        assert_ne!(TrayAction::TogglePrivacy, TrayAction::ToggleWindow);
        assert_ne!(TrayAction::TogglePrivacy, TrayAction::ToggleMarketBreadth);
    }

    #[test]
    fn embedded_icon_has_valid_pixels_and_transparent_background() {
        let (pixels, width, height) = default_icon_rgba();
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
        assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
    }
}

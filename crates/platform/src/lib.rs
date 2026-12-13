//! myStocks 的纯 Rust 平台边界；不依赖 GPUI、Qt 或 UI runtime。
//!
//! # 主线程与事件循环
//!
//! 在 GPUI 的应用事件循环已经开始后，于主线程调用 [`threading::MainThread::new`]，
//! 再创建 [`tray::Tray`]、[`hotkey::HotkeyManager`] 和 [`window::NativeWindow`]。
//! 这些对象均不可跨线程移动；必须在创建它们的线程销毁。Windows 的主线程 token
//! 将第一次调用者固定为 UI 线程，因此应在 runtime 启动时首先创建。
//! macOS 额外通过 `NSThread` 验证操作系统主线程。无需启动第二个原生事件循环。
//! UI 定时器可以轮询 `Tray::try_recv` / `HotkeyManager::try_recv`。
//! 不要直接消费底层 crate 的全局事件 receiver 或设置其全局回调。
//!
//! # GPUI 接入
//!
//! 已核实 gpui-kit 0.13.0 使用 gpui-pre 0.3.16，后者实现
//! `raw-window-handle` 0.6 的 `HasWindowHandle`。GPUI 的固有 `window_handle()`
//! 返回 GPUI 内部句柄，故请显式使用 trait：
//!
//! ```ignore
//! use mystocks_platform::{raw_window_handle::HasWindowHandle, threading::MainThread,
//!     window::{NativeWindow, WindowOptions}};
//! let main_thread = MainThread::new()?;
//! let raw = HasWindowHandle::window_handle(gpui_window)?;
//! let native = NativeWindow::from_handle(raw, &main_thread)?;
//! native.apply(&WindowOptions::floating(true))?;
//! ```
//!
//! 借用的 native handle 仅在原 GPUI 窗口存活时有效，不得缓存到窗口关闭之后。
//! macOS AppKit handle 是 NSView，本 crate 从 `view.window` 获取 NSWindow。
//! 直接 NSWindow / HWND 构造函数是 unsafe，生命周期责任见相应方法的文档。
//!
//! `WindowOptions::transparent` 调整原生背景；UI 仍须为 GPUI 配置透明的 surface。
//! macOS Accessory 对应旧版 Info.plist 的 LSUIElement=true；独立大盘窗口显示时
//! 可显式切到 Regular，关闭时恢复 Accessory。Windows 对应每窗口 taskbar 设置。
//! Windows 的 `Bottom` 保证调用时降到底部，UI 可在显示/系统层级变化后重复调用；
//! Windows 不存在可永久阻止其他应用降层的 "always bottom" 标志。
//!
//! # 网络与失败
//!
//! [`network::bind_socket`] 接受 socket2、std、Tokio 的 AsFd/AsSocket socket，
//! 必须在连接之前调用。显式接口不存在、已停用、缺少地址族或 setsockopt 失败均返回 Err；
//! 不得忽略 Err 并继续走默认路由。Linux 所有桌面/接口绑定能力明确返回 Unsupported。
//! 测试只验证纯逻辑或 mock，不创建托盘、不注册热键、不操作真实窗口。

#![deny(unsafe_op_in_unsafe_fn)]

pub mod capture;
pub mod crash;
pub mod error;
pub mod hotkey;
pub mod instance;
pub mod modifiers;
pub mod network;
pub mod system;
pub mod threading;
pub mod tray;
pub mod window;

pub use error::{Error, Result};
pub use raw_window_handle;

//! 应用用例及界面契约。该 crate 不依赖图形框架、HTTP 客户端或文件格式。
//!
//! 界面通过 [`ui::UiBridge`] 发送命令、读取不可变快照；适配器实现 [`ports::AppServices`]。
//! 因此行情、配置、同步和窗口绘制可以各自替换与测试。

pub mod away;
pub mod ports;
mod presentation;
pub mod runtime;
mod settings;
pub mod ui;

pub use runtime::{Application, ApplicationOptions};

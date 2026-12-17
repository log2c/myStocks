//! myStocks 的纯 Rust 平台边界；不依赖图形框架、Qt 或 UI runtime。
//!
//! 网络接口绑定、单实例保护、更新/重启、诊断崩溃记录和外部路径打开等平台能力由终端应用和服务复用。
//!
//! # 网络与失败
//!
//! [`network::bind_socket`] 接受 socket2、std、Tokio 的 AsFd/AsSocket socket，
//! 必须在连接之前调用。显式接口不存在、已停用、缺少地址族或 setsockopt 失败均返回 Err；
//! 不得忽略 Err 并继续走默认路由。Linux 所有桌面/接口绑定能力明确返回 Unsupported。
//! 测试只验证纯逻辑或 mock，不创建托盘、不注册热键、不操作真实窗口。

#![deny(unsafe_op_in_unsafe_fn)]

pub mod crash;
pub mod error;
pub mod instance;
pub mod network;
pub mod system;

pub use error::{Error, Result};

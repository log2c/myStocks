//! myStocks 的纯领域层。
//!
//! 本 crate 只负责可离线验证的值、状态合并和计算，不访问网络、文件、时钟或界面。
//! 外层传入时间、配置和行情，再把领域结果交给各自的存储、传输及渲染适配器。

pub mod alerts;
pub mod chart;
pub mod config;
pub mod market;
pub mod primitives;
pub mod quote;
pub mod security;
pub mod watchlist;

pub use alerts::*;
pub use chart::*;
pub use config::*;
pub use market::*;
pub use primitives::*;
pub use quote::*;
pub use security::*;
pub use watchlist::*;

/// 过滤旧数据里的 NaN 和正负无穷，统一用 `None` 表示缺失。
pub fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite())
}

/// 成本、昨收、流通股本等只允许严格为正的数值。
pub fn positive(value: Option<f64>) -> Option<f64> {
    finite(value).filter(|number| *number > 0.0)
}

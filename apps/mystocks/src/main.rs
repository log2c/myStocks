//! myStocks 原生桌面入口；仅在这里把业务端口与具体基础设施组装在一起。
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod services;

use anyhow::{Context, Result};
use mystocks_application::{Application, ApplicationOptions};
use std::{path::PathBuf, sync::Arc};

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "myStocks {}\n\n用法：mystocks [--data-dir PATH] [--offline] [--no-cloud-sync] [--settings] [--market] [--check]\n\n--data-dir 使用隔离配置与自选目录，不访问已有配置\n--offline 离线打开界面\n--no-cloud-sync 禁用自动 Gist 同步与自动更新检查\n--check 仅验证配置及行情链路，不打开界面",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let data_dir = arguments
        .iter()
        .position(|arg| arg == "--data-dir")
        .map(|index| {
            arguments
                .get(index + 1)
                .filter(|value| !value.starts_with("--"))
                .map(PathBuf::from)
                .context("--data-dir 需要目录路径")
        })
        .transpose()?;
    let options = ApplicationOptions {
        offline: arguments.iter().any(|arg| arg == "--offline"),
        disable_cloud_sync: data_dir.is_some()
            || arguments.iter().any(|arg| arg == "--no-cloud-sync"),
        show_settings: arguments.iter().any(|arg| arg == "--settings"),
        show_market: arguments.iter().any(|arg| arg == "--market"),
    };
    let services = Arc::new(services::Services::new(data_dir)?);
    let _instance = mystocks_platform::instance::SingleInstance::acquire(services.instance_path())
        .context("myStocks 已在运行，或无法创建实例锁")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("mystocks-worker")
        .build()?;
    let _runtime_guard = runtime.enter();
    if arguments.iter().any(|arg| arg == "--check") {
        return runtime.block_on(services.check(options.offline));
    }
    let (bridge, task) = Application::new(services, options).start();
    let command_bridge = bridge.clone();
    let result = mystocks_ui_gpui::run(bridge);
    let _ = command_bridge.send(mystocks_application::ui::UiCommand::Quit);
    runtime.block_on(async {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), task).await;
    });
    result
}

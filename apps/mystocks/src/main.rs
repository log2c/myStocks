//! myStocks 原生桌面入口；仅在这里把业务端口与具体基础设施组装在一起。
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod services;
mod startup_diagnostics;

use anyhow::{Context, Result};
use mystocks_application::{Application, ApplicationOptions};
use startup_diagnostics::StartupDiagnostics;
use std::{path::PathBuf, sync::Arc, time::Duration};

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
    let paths = services::Services::resolve_paths(data_dir.clone())?;
    let diagnostics = StartupDiagnostics::install(&paths.log_dir)?;
    let options = ApplicationOptions {
        offline: arguments.iter().any(|arg| arg == "--offline"),
        disable_cloud_sync: data_dir.is_some()
            || arguments.iter().any(|arg| arg == "--no-cloud-sync"),
        show_settings: arguments.iter().any(|arg| arg == "--settings"),
        show_market: arguments.iter().any(|arg| arg == "--market"),
    };
    let result = services::Services::with_resources(
        paths,
        diagnostics.logger.clone(),
        diagnostics.session.clone(),
    )
    .and_then(|services| {
        run(
            Arc::new(services),
            options,
            arguments.iter().any(|arg| arg == "--check"),
            &diagnostics,
        )
    });
    match &result {
        Ok(()) => diagnostics.record_event("application_exit status=ok"),
        Err(error) => diagnostics.record_error("main", &format!("{error:#}")),
    }
    result
}

fn run(
    services: Arc<services::Services>,
    options: ApplicationOptions,
    check: bool,
    diagnostics: &StartupDiagnostics,
) -> Result<()> {
    let _instance = mystocks_platform::instance::SingleInstance::acquire(services.instance_path())
        .context("myStocks 已在运行，或无法创建实例锁")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("mystocks-worker")
        .build()
        .context("无法创建后台运行时")?;
    let result = {
        let _runtime_guard = runtime.enter();
        if check {
            runtime.block_on(services.check(options.offline))
        } else {
            let (bridge, mut task) = Application::new(services, options).start();
            let command_bridge = bridge.clone();
            let ui_result = mystocks_ui_gpui::run(bridge);
            let _ = command_bridge.send(mystocks_application::ui::UiCommand::Quit);
            let shutdown_result = runtime.block_on(async {
                match tokio::time::timeout(Duration::from_secs(3), &mut task).await {
                    Ok(Ok(())) => {
                        diagnostics.record_event("application_task_finished status=ok");
                        Ok(())
                    }
                    Ok(Err(error)) => {
                        diagnostics.record_error("application_task_join", &error.to_string());
                        Err(anyhow::anyhow!("后台应用任务退出失败：{error}"))
                    }
                    Err(_) => {
                        task.abort();
                        diagnostics.record_error(
                            "application_shutdown_timeout",
                            "后台应用任务关闭超过 3 秒",
                        );
                        Err(anyhow::anyhow!("后台应用任务关闭超过 3 秒"))
                    }
                }
            });
            match (ui_result, shutdown_result) {
                (Err(ui_error), Err(shutdown_error)) => Err(anyhow::anyhow!(
                    "界面退出失败：{ui_error:#}；后台关闭失败：{shutdown_error:#}"
                )),
                (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
                (Ok(()), Ok(())) => Ok(()),
            }
        }
    };
    // A failed logger or an outstanding blocking task must not defeat the exit deadline.
    runtime.shutdown_timeout(Duration::from_millis(250));
    result
}

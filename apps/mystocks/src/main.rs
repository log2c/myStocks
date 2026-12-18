//! myStocks 原生入口；仅在这里把业务端口与具体基础设施组装在一起。

mod services;
mod startup_diagnostics;

use anyhow::{Context, Result};
use mystocks_application::{Application, ApplicationOptions};
use startup_diagnostics::StartupDiagnostics;
use std::{ffi::OsString, path::PathBuf, sync::Arc, time::Duration};

fn main() -> Result<()> {
    let raw_arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    if raw_arguments.first().is_some_and(|argument| {
        argument == std::ffi::OsStr::new(mystocks_platform::system::APPLY_UPDATE_ARGUMENT)
    }) {
        return apply_update_helper(&raw_arguments);
    }
    schedule_update_helper_cleanup();
    let arguments: Vec<String> = raw_arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    if arguments.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "myStocks {}\n\n用法：mystocks [--data-dir PATH] [--offline] [--no-cloud-sync] [--settings] [--market] [--check] [--import-legacy PATH]\n\n默认在交互式终端显示自选行情与分时图（需要 TTY）\n--settings 打开终端内设置页\n--market 打开终端内市场页\n--data-dir 使用隔离配置与自选目录，不访问已有配置\n--offline 离线打开界面\n--no-cloud-sync 禁用自动 Gist 同步与自动更新检查\n--check 仅验证配置及行情链路，不打开界面\n--import-legacy PATH 显式合并旧 data.yaml 到 watchlist.yaml 后退出，保留源文件及已有自选",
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
    // Import is a local one-shot operation: no service/config bootstrap, TUI or network.
    if let Some(index) = raw_arguments
        .iter()
        .position(|arg| arg == "--import-legacy")
    {
        let source = raw_arguments
            .get(index + 1)
            .filter(|value| !value.to_string_lossy().starts_with("--"))
            .map(PathBuf::from)
            .context("--import-legacy 需要旧 data.yaml 路径")?;
        let parent = paths.data_file.parent().context("自选数据路径缺少父目录")?;
        std::fs::create_dir_all(parent).context("无法创建实例目录")?;
        let _instance =
            mystocks_platform::instance::SingleInstance::acquire(parent.join("myStocks.lock"))
                .context("myStocks 已在运行，或无法创建实例锁")?;
        let report =
            mystocks_infrastructure::DataStore::new(paths.data_file).import_legacy(source)?;
        println!("{}", report.summary());
        return Ok(());
    }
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

fn schedule_update_helper_cleanup() {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("update-helper-cleanup".into())
        .spawn(move || {
            for _ in 0..8 {
                match mystocks_platform::system::cleanup_update_helpers(&executable) {
                    Ok(false) | Err(_) => break,
                    Ok(true) => std::thread::sleep(Duration::from_millis(250)),
                }
            }
        });
}

fn apply_update_helper(arguments: &[OsString]) -> Result<()> {
    use mystocks_platform::system::{
        APPLY_UPDATE_ARGUMENT, UPDATE_LAUNCH_ARGUMENTS_MARKER, UPDATE_PARENT_PID_ARGUMENT,
        UPDATE_STAGING_ARGUMENT, UPDATE_TARGET_ARGUMENT, UPDATE_WORKING_DIR_ARGUMENT,
        UpdateApplyRequest, apply_update_and_restart,
    };
    let value_after = |name: &str| {
        arguments
            .iter()
            .position(|argument| argument == std::ffi::OsStr::new(name))
            .and_then(|index| arguments.get(index + 1))
            .cloned()
    };
    let staged_bundle = value_after(UPDATE_STAGING_ARGUMENT)
        .map(PathBuf::from)
        .context("更新 helper 缺少 staging 路径")?;
    let target_bundle = value_after(UPDATE_TARGET_ARGUMENT)
        .map(PathBuf::from)
        .context("更新 helper 缺少目标路径")?;
    let parent_pid = value_after(UPDATE_PARENT_PID_ARGUMENT)
        .context("更新 helper 缺少父进程")?
        .to_string_lossy()
        .parse::<u32>()
        .context("更新 helper 父进程无效")?;
    let working_dir = value_after(UPDATE_WORKING_DIR_ARGUMENT).map(PathBuf::from);
    let marker = arguments
        .iter()
        .position(|argument| argument == std::ffi::OsStr::new(UPDATE_LAUNCH_ARGUMENTS_MARKER))
        .context("更新 helper 缺少启动参数标记")?;
    let launch_args = arguments.get(marker + 1..).unwrap_or_default().to_vec();
    if !arguments
        .first()
        .is_some_and(|argument| argument == std::ffi::OsStr::new(APPLY_UPDATE_ARGUMENT))
    {
        anyhow::bail!("更新 helper 参数无效");
    }
    let request = UpdateApplyRequest {
        staged_bundle,
        target_bundle: target_bundle.clone(),
        parent_pid,
        launch_args: launch_args.clone(),
        working_dir: working_dir.clone(),
    };
    match apply_update_and_restart(&request) {
        Ok(_) => Ok(()),
        Err(error) => {
            // The old process has already exited at this point. If replacement
            // or launch failed after rollback, reopen the existing installation
            // instead of leaving the application closed.
            if let Ok(executable) =
                mystocks_platform::system::application_bundle_executable(&target_bundle)
            {
                let mut command = std::process::Command::new(executable);
                command
                    .args(&launch_args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if let Some(directory) = working_dir.as_ref().filter(|path| path.is_dir()) {
                    command.current_dir(directory);
                }
                let _ = command.spawn();
            }
            Err(anyhow::anyhow!(error.to_string()))
        }
    }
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
            let launch_page = if options.show_settings {
                mystocks_ui_ratatui::Page::Settings
            } else if options.show_market {
                mystocks_ui_ratatui::Page::Market
            } else {
                mystocks_ui_ratatui::Page::Quotes
            };
            let (bridge, mut task) = Application::new(services, options).start();
            let command_bridge = bridge.clone();
            let ui_result =
                mystocks_ui_ratatui::run(bridge, launch_page).map_err(anyhow::Error::from);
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

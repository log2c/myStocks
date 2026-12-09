//! 用真正的 GPUI renderer 验证布局，不启动网络、托盘或全局热键。
use crate::*;
use gpui_kit::test::TestWindowExt as _;

/// 生成确定性的渲染测试图，只用于验收和回归。
#[cfg(feature = "visual-tests")]
pub fn render_acceptance(output: &std::path::Path) -> anyhow::Result<()> {
    use gpui_kit::{
        HeadlessAppContext,
        component::{Theme, ThemeMode},
    };
    use mystocks_application::ui::*;
    use std::future::Future;

    fn ready<T: 'static>(task: Task<T>) -> T {
        let mut task = std::pin::pin!(task);
        match task
            .as_mut()
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("window task has not settled"),
        }
    }
    std::fs::create_dir_all(output)?;
    let mut settings = mystocks_application::ui::SettingsView {
        sections: vec![SettingsSection {
            id: "refresh".into(),
            title: "刷新与交易时段".into(),
            fields: vec![
                SettingField {
                    key: "refresh.poll_ms".into(),
                    label: "行情轮询间隔（毫秒）".into(),
                    help: "快照和推送按配置调度，行情工作不会阻塞界面。".into(),
                    value: serde_json::json!(1000),
                    kind: FieldKind::Number {
                        min: 500.,
                        max: 60000.,
                        step: 100.,
                    },
                    enabled: true,
                },
                SettingField {
                    key: "refresh.debug_ignore_trading_time".into(),
                    label: "忽略交易时间".into(),
                    help: "调试时允许在非交易时间持续请求行情。".into(),
                    value: serde_json::json!(false),
                    kind: FieldKind::Bool,
                    enabled: true,
                },
            ],
        }],
        ..SettingsView::default()
    };
    let text_field = |key: &str, label: &str| SettingField {
        key: key.into(),
        label: label.into(),
        help: String::new(),
        value: serde_json::json!(""),
        kind: FieldKind::Text,
        enabled: true,
    };
    settings.sections.extend([
        SettingsSection {
            id: "network".into(),
            title: "网络".into(),
            fields: vec![
                text_field("network.proxy_host", "代理地址"),
                SettingField {
                    key: "network.proxy_port".into(),
                    label: "代理端口".into(),
                    help: String::new(),
                    value: serde_json::json!(0),
                    kind: FieldKind::Number {
                        min: 0.,
                        max: 65535.,
                        step: 1.,
                    },
                    enabled: true,
                },
            ],
        },
        SettingsSection {
            id: "tdx".into(),
            title: "通达信".into(),
            fields: vec![
                text_field("tdx.main_server", "主行情节点"),
                text_field("tdx.ex_server", "扩展行情节点"),
            ],
        },
    ]);
    let mut snapshot = AppSnapshot {
        startup: StartupState::Ready,
        language: "zh_CN".into(),
        active_group: "关注".into(),
        settings,
        visibility: Visibility {
            floating: true,
            market: true,
            settings: true,
            ..Visibility::default()
        },
        groups: vec![
            GroupView {
                name: "关注".into(),
                ..GroupView::default()
            },
            GroupView {
                name: "所有".into(),
                is_all: true,
                ..GroupView::default()
            },
        ],
        columns: [(1, "名称"), (2, "价格"), (3, "涨跌幅"), (9, "涨速")]
            .into_iter()
            .map(|(id, title)| ColumnView {
                id,
                title: title.into(),
                visible: true,
                max_width: 0.,
            })
            .collect(),
        ..AppSnapshot::default()
    };
    // 仅渲染验收夹具；生产数据路径从不使用此处的行情。
    snapshot.rows = vec![
        fixture_quote("tdx:main:1:000001", "上证指数", 3387.23, 0.42, true),
        fixture_quote("tdx:main:1:600519", "贵州茅台", 1432.50, -0.83, false),
        fixture_quote("tdx:ex:31:00700", "H腾讯控股", 422.40, 1.28, false),
    ];
    snapshot.market.summary = MarketSummary {
        up: Some(3562),
        flat: Some(184),
        down: Some(1739),
        limit_up: Some(68),
        limit_down: Some(12),
        turnover: Some(1.36e12),
        previous_turnover: Some(1.21e12),
        forecast: Some(1.68e12),
        updated_at: "渲染测试夹具 · 非实时行情".into(),
    };
    snapshot.market.timeline = (0..60)
        .map(|index| BreadthPoint {
            timestamp: 1796693400000 + index * 60000,
            up: Some((1900 + index * 25) as u32),
            down: Some((3200 - index * 17) as u32),
            limit_up: Some(30),
            limit_down: Some(12),
        })
        .collect();
    snapshot.market.sectors = vec![
        RankedRow {
            code: "tdx:main:1:881156".into(),
            name: "半导体".into(),
            pct: Some(3.42),
            net_inflow: Some(2.7e9),
            board: true,
            ..RankedRow::default()
        },
        RankedRow {
            code: "tdx:main:1:881124".into(),
            name: "电力设备".into(),
            pct: Some(2.18),
            net_inflow: Some(1.6e9),
            board: true,
            ..RankedRow::default()
        },
    ];
    snapshot.chart = ChartView {
        code: "tdx:main:1:600519".into(),
        name: "贵州茅台".into(),
        period: ChartPeriod::Day,
        pre_close: Some(1430.),
        cost: Some(1400.),
        total_shares: Some(125619.78),
        candles: (0..100)
            .map(|index| {
                let open = 1400. + index as f64 * 0.4 + (index as f64 * 0.4).sin() * 16.;
                let close = open + (index as f64 * 0.8).sin() * 8.;
                Candle {
                    timestamp: 1700000000000 + index * 86400000,
                    label: format!("2026-{:02}-{:02}", 9 + index / 28, index % 28 + 1),
                    open,
                    high: open.max(close) + 5.,
                    low: open.min(close) - 4.,
                    close,
                    volume: 100000. + (index as f64 * 0.5).sin().abs() * 100000.,
                    amount: Some(2.1e9),
                    turnover: Some(0.2),
                    pre_close: Some(open - 2.),
                }
            })
            .collect(),
        ..ChartView::default()
    };
    snapshot.constituents = ConstituentView {
        code: "tdx:main:1:881156".into(),
        name: "半导体".into(),
        rows: snapshot.market.sectors.clone(),
        ..ConstituentView::default()
    };
    for (kind, filename, width, height) in [
        (WindowKind::Floating, "floating.png", 480., 220.),
        (WindowKind::Market, "market.png", 1240., 820.),
        (WindowKind::Settings, "settings.png", 960., 680.),
        (WindowKind::Chart, "chart.png", 1060., 720.),
    ] {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(gpui_kit::assets::Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
        });
        let state = Arc::new(snapshot.clone());
        let (bridge, mut commands, _publisher) = UiBridge::channel(snapshot.clone(), 64);
        let pending = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(width), px(height)),
                    ))),
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                move |window, cx| cx.new(|cx| AppView::new(kind, bridge, state, window, cx)),
            )
        });
        cx.run_until_parked();
        let (handle, view) = ready(pending)?;
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })?;
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
        let image = cx.capture_screenshot(handle)?;
        anyhow::ensure!(
            image.width() > 100 && image.height() > 50,
            "rendered window is empty"
        );
        image.save(output.join(filename))?;
        println!(
            "Rendered {} ({}×{})",
            filename,
            image.width(),
            image.height()
        );
        while commands.try_recv().is_ok() {}
        match kind {
            WindowKind::Settings => {
                cx.update_window(handle, |_, window, cx| {
                    window.click("refresh.debug_ignore_trading_time", cx)
                })?;
                assert!(std::iter::from_fn(||commands.try_recv().ok()).any(|command|matches!(command,UiCommand::SetSetting{key,value} if key=="refresh.debug_ignore_trading_time"&&value==serde_json::json!(true))));
                cx.update_window(handle, |_, window, cx| window.click("settings-save", cx))?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok())
                        .any(|command| matches!(command, UiCommand::SaveSettings))
                );
                cx.update_window(handle, |_, window, cx| window.click("nav-network", cx))?;
                // 直接修改输入实体，刻意不触发 Enter/Blur，以验证按钮自身 flush。
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.inputs["network.proxy_host"]
                            .update(cx, |input, cx| input.set_value("127.0.0.1", window, cx));
                    });
                    window.click("nav-tdx", cx);
                })?;
                cx.update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        for (key, value) in [
                            ("tdx.main_server", "192.0.2.10:7709"),
                            ("tdx.ex_server", "192.0.2.11:7727"),
                        ] {
                            view.inputs[key]
                                .update(cx, |input, cx| input.set_value(value, window, cx));
                        }
                    });
                })?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok()).all(|command| !matches!(
                        command,
                        UiCommand::SetSetting { .. } | UiCommand::ProbeServers { .. }
                    ))
                );
                for (button, extended) in [("probe-main", false), ("probe-ex", true)] {
                    cx.update_window(handle, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.inputs["network.proxy_port"].update(cx, |input, cx| {
                                input.set_value("invalid-port", window, cx)
                            });
                        });
                        window.click(button, cx);
                    })?;
                    assert!(
                        std::iter::from_fn(|| commands.try_recv().ok()).all(|command| !matches!(
                            command,
                            UiCommand::SetSetting { .. } | UiCommand::ProbeServers { .. }
                        )),
                        "invalid input must prevent both partial submission and probing"
                    );
                    cx.update_window(handle, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.inputs["network.proxy_port"]
                                .update(cx, |input, cx| input.set_value("1080", window, cx));
                        });
                        window.click(button, cx);
                    })?;
                    let submitted: Vec<_> =
                        std::iter::from_fn(|| commands.try_recv().ok()).collect();
                    assert!(
                        matches!(submitted.last(), Some(UiCommand::ProbeServers { extended: actual }) if *actual == extended)
                    );
                    for (key, value) in [
                        ("network.proxy_host", serde_json::json!("127.0.0.1")),
                        ("network.proxy_port", serde_json::json!(1080)),
                        ("tdx.main_server", serde_json::json!("192.0.2.10:7709")),
                        ("tdx.ex_server", serde_json::json!("192.0.2.11:7727")),
                    ] {
                        assert!(submitted[..submitted.len() - 1].iter().any(|command| {
                            matches!(command, UiCommand::SetSetting { key: actual_key, value: actual_value } if actual_key == key && actual_value == &value)
                        }), "{key} must be submitted before {button}");
                    }
                }
            }
            WindowKind::Market => {
                cx.update_window(handle, |_, window, cx| {
                    window.click(("rank-open", 0usize), cx)
                })?;
                assert!(std::iter::from_fn(||commands.try_recv().ok()).any(|command|matches!(command,UiCommand::OpenConstituents{code,..} if code=="tdx:main:1:881156")));
                cx.update_window(handle, |_, window, cx| {
                    window.click(("market-tab", 1usize), cx)
                })?;
                cx.run_until_parked();
            }
            WindowKind::Chart => {
                cx.update_window(handle, |_, window, cx| {
                    window.click(("chart-period", 2usize), cx)
                })?;
                assert!(
                    std::iter::from_fn(|| commands.try_recv().ok()).any(|command| matches!(
                        command,
                        UiCommand::SetChartPeriod {
                            period: ChartPeriod::Week,
                            hover: false
                        }
                    ))
                );
            }
            _ => {}
        }
        println!("Verified {:?} control events", kind);
    }
    Ok(())
}

#[cfg(feature = "visual-tests")]
fn fixture_quote(
    code: &str,
    name: &str,
    price: f64,
    pct: f64,
    is_index: bool,
) -> mystocks_application::ui::QuoteRow {
    use mystocks_application::ui::*;
    let mut cells = vec![Cell::default(); 10];
    cells[0].text = code.rsplit(':').next().unwrap_or(code).into();
    cells[1].text = name.into();
    let tone = if pct > 0. { Tone::Up } else { Tone::Down };
    cells[2] = Cell {
        text: format!("{price:.3}"),
        tone,
        value: Some(price),
    };
    cells[3] = Cell {
        text: format!("{pct:+.2}%"),
        tone,
        value: Some(pct),
    };
    cells[9] = Cell {
        text: if is_index {
            String::new()
        } else {
            "+0.12%".into()
        },
        tone: Tone::Up,
        value: Some(0.12),
    };
    QuoteRow {
        code: code.into(),
        name: name.into(),
        cells,
        is_index,
        flash: false,
    }
}

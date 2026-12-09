//! 市场总览与成分窗口。列表操作只发送应用命令，数据来自可订阅快照。
//! 根据实际窗口宽度切换分析/排行双栏与纵向滚动布局。
use crate::{AppView, charts, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{button::*, *},
    *,
};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;

impl AppView {
    pub(crate) fn render_market(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let market = self.snapshot.market.clone();
        let summary = &market.summary;
        let width: f32 = window.bounds().size.width.into();
        let height: f32 = window.bounds().size.height.into();
        let wide = width >= 1100.;
        let analysis_width = (width - 44.) * 2. / 3.;
        let panel_height = (height - 340.).max(400.);
        let tabs = ["涨跌趋势", "涨跌分布", "涨跌停池"];
        let rank_tabs = ["行业", "概念", "小时人气", "今日人气"];
        let mut analysis = div()
            .v_flex()
            .min_w_0()
            .gap_3()
            .h(px(panel_height))
            .flex_shrink_0()
            .when(wide, |this| this.w(px(analysis_width)))
            .when(!wide, |this| this.w_full())
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(tabs.iter().enumerate().map(|(index, label)| {
                        Button::new(("market-tab", index))
                            .label(*label)
                            .small()
                            .when(self.market_tab == index, |button| button.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.market_tab = index;
                                cx.notify();
                            }))
                    })),
            );
        analysis = match self.market_tab {
            0 => {
                // 图例在画布外，只对应画布中的上涨/下跌曲线；不改变 breadth_canvas 契约。
                let latest = market.timeline.last();
                analysis.child(
                    section("全市场涨跌趋势", cx)
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .child(
                            div()
                                .h_flex()
                                .flex_wrap()
                                .gap_3()
                                .text_xs()
                                .child(div().text_color(rgb(UP)).child(format!(
                                    "● 上涨 {} 家",
                                    count(latest.and_then(|p| p.up))
                                )))
                                .child(div().text_color(rgb(DOWN)).child(format!(
                                    "● 下跌 {} 家",
                                    count(latest.and_then(|p| p.down))
                                )))
                                .child(div().text_color(rgb(MUTED)).child("最新采样 · 单位：家")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .when(
                                    !market
                                        .timeline
                                        .iter()
                                        .any(|p| p.up.is_some() || p.down.is_some()),
                                    |this| {
                                        this.child(empty_state(
                                            "暂无趋势数据",
                                            "等待市场涨跌家数采样",
                                            cx,
                                        ))
                                    },
                                )
                                .when(
                                    market
                                        .timeline
                                        .iter()
                                        .any(|p| p.up.is_some() || p.down.is_some()),
                                    |this| {
                                        this.child(charts::breadth_canvas(market.timeline.clone()))
                                    },
                                ),
                        ),
                )
            }
            1 => {
                let max = market
                    .distribution
                    .iter()
                    .map(|bucket| bucket.count)
                    .max()
                    .unwrap_or(1)
                    .max(1) as f32;
                analysis.child(
                    section("全市场涨跌分布 · 家", cx)
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .child(
                            div()
                                .id("market-distribution-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .when(market.distribution.is_empty(), |this| {
                                    this.child(empty_state("暂无分布数据", "等待市场涨跌分布", cx))
                                })
                                .children(market.distribution.iter().enumerate().map(
                                    |(index, bucket)| {
                                        let color = if index < 5 {
                                            DOWN
                                        } else if index > 5 {
                                            UP
                                        } else {
                                            MUTED
                                        };
                                        div()
                                            .h_flex()
                                            .gap_3()
                                            .items_center()
                                            .h(px(27.))
                                            .child(
                                                div()
                                                    .w(px(82.))
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .text_color(rgb(MUTED))
                                                    .child(bucket.label.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h(px(12.))
                                                    .rounded_sm()
                                                    .bg(rgb(BORDER))
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(relative(bucket.count as f32 / max))
                                                            .rounded_sm()
                                                            .bg(rgb(color)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w(px(50.))
                                                    .flex_shrink_0()
                                                    .text_right()
                                                    .child(bucket.count.to_string()),
                                            )
                                    },
                                )),
                        ),
                )
            }
            _ => {
                let down = self.market_limit_down;
                let rows = if down {
                    &market.limit_down
                } else {
                    &market.limit_up
                };
                analysis.child(
                    section("涨跌停池", cx)
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .child(
                            div()
                                .h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    Button::new("limit-up-tab")
                                        .label(format!("涨停 {}", count(summary.limit_up)))
                                        .small()
                                        .when(!down, |button| button.primary())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.market_limit_down = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("limit-down-tab")
                                        .label(format!("跌停 {}", count(summary.limit_down)))
                                        .small()
                                        .when(down, |button| button.primary())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.market_limit_down = true;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .h_flex()
                                .gap_3()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(div().w(px(150.)).flex_shrink_0().child("证券 / 代码"))
                                .child(
                                    div()
                                        .w(px(68.))
                                        .flex_shrink_0()
                                        .text_right()
                                        .child("涨跌幅"),
                                )
                                .child(div().flex_1().child("涨跌停原因")),
                        )
                        .child(
                            div()
                                .id("limit-pool-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .when(rows.is_empty(), |this| {
                                    this.child(empty_state(
                                        "暂无证券",
                                        "当前交易日的涨跌停池尚无返回记录",
                                        cx,
                                    ))
                                })
                                .children(rows.iter().enumerate().map(|(index, row)| {
                                    let bridge = self.bridge.clone();
                                    let code = row.code.clone();
                                    let name = row.name.clone();
                                    div()
                                        .id(("limit-row", index))
                                        .h_flex()
                                        .items_center()
                                        .py_2()
                                        .gap_3()
                                        .border_b_1()
                                        .border_color(rgb(BORDER))
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .v_flex()
                                                .w(px(150.))
                                                .flex_shrink_0()
                                                .gap_1()
                                                .child(market_text(&row.name))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(MUTED))
                                                        .child(market_code(&row.code)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(68.))
                                                .flex_shrink_0()
                                                .text_right()
                                                .text_color(price_color(row.pct))
                                                .child(percent(row.pct)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .text_color(rgb(MUTED))
                                                .child(market_text(&row.reason)),
                                        )
                                        .on_click(move |_, _, _| {
                                            send(
                                                &bridge,
                                                UiCommand::OpenChart {
                                                    code: code.clone(),
                                                    name: name.clone(),
                                                    period: ChartPeriod::Timeline,
                                                    hover: false,
                                                },
                                            )
                                        })
                                })),
                        ),
                )
            }
        };
        let ranked = match self.rank_tab {
            0 => market.sectors.clone(),
            1 => market.concepts.clone(),
            2 => market.hot_hour.clone(),
            _ => market.hot_day.clone(),
        };
        let ranking =
            section("市场排行", cx)
                .p_3()
                .min_w_0()
                .min_h_0()
                .h(px(if wide { panel_height } else { 480. }))
                .when(wide, |this| this.flex_1())
                .when(!wide, |this| this.w_full().flex_shrink_0())
                .child(div().h_flex().flex_wrap().gap_1().children(
                    rank_tabs.iter().enumerate().map(|(index, label)| {
                        Button::new(("rank-tab", index))
                            .label(*label)
                            .small()
                            .when(self.rank_tab == index, |button| button.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rank_tab = index;
                                cx.notify();
                            }))
                    }),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(if self.rank_tab >= 2 {
                            "热度为服务端原始热度值；— 表示未知"
                        } else {
                            "净流入：元（万 / 亿 / 万亿）；— 表示未知"
                        }),
                )
                .child(self.ranked_list(ranked, false, cx));
        let content = div()
            .id("market-content-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .v_flex()
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                summary_card("涨 / 平 / 跌（家）", String::new(), TEXT)
                                    .min_w(px(260.))
                                    .child(
                                        div()
                                            .h_flex()
                                            .flex_wrap()
                                            .gap_3()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(
                                                div()
                                                    .text_color(rgb(UP))
                                                    .child(format!("涨 {}", count(summary.up))),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgb(MUTED))
                                                    .child(format!("平 {}", count(summary.flat))),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgb(DOWN))
                                                    .child(format!("跌 {}", count(summary.down))),
                                            ),
                                    ),
                            )
                            .child(summary_card(
                                "涨停 / 跌停（家）",
                                format!(
                                    "{} / {}",
                                    count(summary.limit_up),
                                    count(summary.limit_down)
                                ),
                                TEXT,
                            ))
                            .child(
                                summary_card("两市成交额", amount(summary.turnover), ACCENT)
                                    .id("market-turnover-card")
                                    .min_w(px(260.))
                                    .child(
                                        div()
                                            .id("market-turnover-details")
                                            .h_flex()
                                            .flex_wrap()
                                            .gap_3()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(format!(
                                                "昨日成交 {}",
                                                amount(summary.previous_turnover)
                                            ))
                                            .child(format!(
                                                "成交增量 {}",
                                                amount(
                                                    summary
                                                        .turnover
                                                        .zip(summary.previous_turnover)
                                                        .map(|(a, b)| a - b)
                                                )
                                            ))
                                            .child(format!(
                                                "全天预测 {}",
                                                amount(summary.forecast)
                                            )),
                                    ),
                            ),
                    )
                    .when(!market.indexes.is_empty(), |this| {
                        this.child(div().h_flex().flex_wrap().gap_2().children(
                            market.indexes.iter().enumerate().map(|(index, row)| {
                                let bridge = self.bridge.clone();
                                let code = row.code.clone();
                                let name = row.name.clone();
                                div()
                                    .id(("market-index", index))
                                    .v_flex()
                                    .flex_1()
                                    .min_w(px(170.))
                                    .p_2()
                                    .gap_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(BORDER))
                                    .bg(rgb(PANEL))
                                    .cursor_pointer()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(market_text(&row.name)),
                                    )
                                    .child(div().h_flex().flex_wrap().gap_2().children(
                                        (2..=3).map(|column| {
                                            let cell = row.cells.get(column);
                                            let text = cell
                                                .filter(|cell| {
                                                    cell.value.is_some_and(f64::is_finite)
                                                })
                                                .map(|cell| market_text(&cell.text))
                                                .unwrap_or_else(|| "—".into());
                                            div()
                                                .text_color(
                                                    cell.map(|cell| tone_color(cell.tone, cx))
                                                        .unwrap_or_else(|| rgb(MUTED).into()),
                                                )
                                                .child(text)
                                        }),
                                    ))
                                    .on_click(move |_, _, _| {
                                        send(
                                            &bridge,
                                            UiCommand::OpenChart {
                                                code: code.clone(),
                                                name: name.clone(),
                                                period: ChartPeriod::Timeline,
                                                hover: false,
                                            },
                                        )
                                    })
                            }),
                        ))
                    })
                    .child(
                        div()
                            .h_flex()
                            .when(!wide, |this| this.flex_col())
                            .items_stretch()
                            .gap_3()
                            .child(analysis)
                            .child(ranking),
                    )
                    .when(market.error.is_some(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0xe5b667))
                                .child(market.error.clone().unwrap_or_default()),
                        )
                    }),
            );
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        base()
            .child(window_header(
                "市场全景",
                if market.loading {
                    "正在刷新市场数据".to_string()
                } else {
                    market_text(&summary.updated_at)
                },
                WindowKind::Market,
                &self.bridge,
                drag,
            ))
            .child(content)
    }

    pub(crate) fn render_constituents(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let view = self.snapshot.constituents.clone();
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        let chart = UiCommand::OpenChart {
            code: view.code.clone(),
            name: view.name.clone(),
            period: ChartPeriod::Timeline,
            hover: false,
        };
        let refresh = UiCommand::OpenConstituents {
            code: view.code.clone(),
            name: view.name.clone(),
        };
        // 通用 window_header 的“刷新”不拉取成分；这里复用同样的组件，但明确发送成分命令。
        base()
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, drag)
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(market_text(&view.name)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(if view.loading {
                                        "正在刷新成分行情…".to_string()
                                    } else {
                                        format!(
                                            "{} 个已返回成分 · 点击证券查看走势",
                                            view.rows.len()
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(action_button(
                                "board-chart",
                                "查看板块走势",
                                &self.bridge,
                                chart,
                            ))
                            .child(action_button(
                                "window-refresh",
                                "刷新成分",
                                &self.bridge,
                                refresh,
                            ))
                            .child(action_button(
                                "window-settings",
                                "设置",
                                &self.bridge,
                                UiCommand::SetWindowVisible {
                                    window: WindowKind::Settings,
                                    visible: true,
                                },
                            ))
                            .child(action_button(
                                "window-close",
                                "关闭",
                                &self.bridge,
                                close_command(WindowKind::Constituents),
                            )),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .p_4()
                    .gap_3()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("金额列按元换算为万 / 亿 / 万亿；缺失数据为 —，排序时始终置后"),
                    )
                    .child(self.ranked_list(view.rows, true, cx))
                    .when(view.error.is_some(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(UP))
                                .child(view.error.clone().unwrap_or_default()),
                        )
                    }),
            )
    }

    fn ranked_list(
        &mut self,
        mut rows: Vec<RankedRow>,
        detailed: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let columns = MarketColumn::for_view(detailed, self.rank_tab);
        sort_market_rows(&mut rows, columns, self.sort_column, self.sort_desc);
        let mut headers = div()
            .h_flex()
            .items_center()
            .gap_1()
            .pb_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("证券 / 代码"),
            );
        for &column in columns {
            let id = column.id();
            let label = if self.sort_column == id {
                format!(
                    "{} {}",
                    column.label(),
                    if self.sort_desc { "↓" } else { "↑" }
                )
            } else {
                column.label().to_string()
            };
            headers = headers.child(
                div()
                    .w(px(column.width()))
                    .flex_shrink_0()
                    .h_flex()
                    .justify_end()
                    .child(
                        Button::new(("rank-sort", id))
                            .label(label)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.sort_column == id {
                                    this.sort_desc = !this.sort_desc;
                                } else {
                                    this.sort_column = id;
                                    this.sort_desc = true;
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        headers = headers.child(
            div()
                .w(px(32.))
                .flex_shrink_0()
                .text_xs()
                .text_right()
                .text_color(rgb(MUTED))
                .child("自选"),
        );
        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .child(headers)
            .child(
                div()
                    .id(if detailed {
                        "members-scroll"
                    } else {
                        "rank-scroll"
                    })
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |this| {
                        this.child(empty_state(
                            if detailed {
                                "暂无成分行情"
                            } else {
                                "暂无排行"
                            },
                            if detailed {
                                "可使用右上方“刷新成分”重新加载"
                            } else {
                                "等待服务端返回所选排行"
                            },
                            cx,
                        ))
                    })
                    .children(rows.iter().enumerate().map(|(index, row)| {
                        let bridge = self.bridge.clone();
                        let code = row.code.clone();
                        let name = row.name.clone();
                        let board = row.board;
                        let mutation = if row.watched {
                            WatchMutation::Remove(row.code.clone())
                        } else {
                            WatchMutation::Add(WatchEntry {
                                code: row.code.clone(),
                                name: row.name.clone(),
                                cost: None,
                            })
                        };
                        let mut cells = div().h_flex().gap_1().items_center().child(
                            div()
                                .id(("rank-open", index))
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .cursor_pointer()
                                .v_flex()
                                .gap_1()
                                .child(div().font_weight(FontWeight::MEDIUM).child(format!(
                                    "{:02}  {}",
                                    index + 1,
                                    market_text(&row.name)
                                )))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(market_code(&row.code)),
                                )
                                .on_click(move |_, _, _| {
                                    send(
                                        &bridge,
                                        if board {
                                            UiCommand::OpenConstituents {
                                                code: code.clone(),
                                                name: name.clone(),
                                            }
                                        } else {
                                            UiCommand::OpenChart {
                                                code: code.clone(),
                                                name: name.clone(),
                                                period: ChartPeriod::Timeline,
                                                hover: false,
                                            }
                                        },
                                    )
                                })
                                .test_support(),
                        );
                        for &column in columns {
                            let color = match column {
                                MarketColumn::Pct
                                | MarketColumn::YearPct
                                | MarketColumn::NetInflow => price_color(column.value(row)),
                                _ => rgb(TEXT).into(),
                            };
                            cells = cells.child(
                                div()
                                    .w(px(column.width()))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(color)
                                    .child(column.text(row)),
                            );
                        }
                        cells = cells.child(
                            div()
                                .w(px(32.))
                                .flex_shrink_0()
                                .h_flex()
                                .justify_end()
                                .child(
                                    action_button(
                                        ("rank-watch", index),
                                        if row.watched { "−" } else { "+" },
                                        &self.bridge,
                                        UiCommand::MutateWatchlist(mutation),
                                    )
                                    .ghost()
                                    .xsmall(),
                                ),
                        );
                        div()
                            .id(("rank-row", index))
                            .v_flex()
                            .py_2()
                            .gap_1()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(cells)
                            .when(!row.tags.is_empty(), |this| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(row.tags.join(" · ")),
                                )
                            })
                    })),
            )
    }
}

/// 排序 ID 保留原有 1=涨幅、2=净流入、3=年涨幅、4=市值；新增 5=热度、6=价格。
#[derive(Clone, Copy)]
enum MarketColumn {
    Pct,
    NetInflow,
    YearPct,
    MarketCap,
    Heat,
    Price,
}

impl MarketColumn {
    fn for_view(detailed: bool, rank_tab: usize) -> &'static [Self] {
        if detailed {
            &[Self::Price, Self::Pct, Self::MarketCap, Self::YearPct]
        } else if rank_tab >= 2 {
            &[Self::Pct, Self::Heat, Self::YearPct]
        } else {
            &[Self::Pct, Self::NetInflow, Self::YearPct]
        }
    }

    fn id(self) -> usize {
        match self {
            Self::Pct => 1,
            Self::NetInflow => 2,
            Self::YearPct => 3,
            Self::MarketCap => 4,
            Self::Heat => 5,
            Self::Price => 6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pct => "涨跌幅",
            Self::NetInflow => "净流入",
            Self::YearPct => "年涨幅",
            Self::MarketCap => "市值",
            Self::Heat => "热度",
            Self::Price => "现价",
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::NetInflow | Self::MarketCap | Self::Heat => 84.,
            _ => 68.,
        }
    }

    fn value(self, row: &RankedRow) -> Option<f64> {
        match self {
            Self::Pct => row.pct,
            Self::NetInflow => row.net_inflow,
            Self::YearPct => row.year_pct,
            Self::MarketCap => row.market_cap,
            Self::Heat => row.heat,
            Self::Price => row.price,
        }
        .filter(|value| value.is_finite())
    }

    fn text(self, row: &RankedRow) -> String {
        let value = self.value(row);
        match self {
            Self::Pct | Self::YearPct => percent(value),
            Self::NetInflow | Self::MarketCap => amount(value),
            Self::Heat => value
                .map(|value| value.to_string())
                .unwrap_or_else(|| "—".into()),
            Self::Price => number(value, 2),
        }
    }
}

// 只接受当前表格实际显示的排序列；不同排行切换不按隐藏字段排序。
fn sort_market_rows(
    rows: &mut [RankedRow],
    columns: &[MarketColumn],
    sort_column: usize,
    sort_desc: bool,
) {
    if let Some(column) = columns.iter().find(|column| column.id() == sort_column) {
        rows.sort_by(|a, b| match (column.value(a), column.value(b)) {
            (Some(a), Some(b)) if sort_desc => b.total_cmp(&a),
            (Some(a), Some(b)) => a.total_cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
    }
}

fn summary_card(title: &str, value: String, color: u32) -> Div {
    div()
        .v_flex()
        .flex_1()
        .min_w(px(180.))
        .px_3()
        .py_2()
        .gap_1()
        .rounded_lg()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(title.to_owned()),
        )
        .when(!value.is_empty(), |this| {
            this.child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color))
                    .child(value),
            )
        })
}

fn market_text(value: &str) -> String {
    if value.trim().is_empty() {
        "—".into()
    } else {
        value.to_string()
    }
}

fn market_code(value: &str) -> String {
    market_text(value.rsplit(':').next().unwrap_or(value))
}

#[cfg(test)]
mod tests {
    use super::{MarketColumn, RankedRow, sort_market_rows};

    #[test]
    fn columns_match_board_popularity_and_constituent_semantics() {
        for (detailed, tab, expected) in [
            (false, 0, vec![1, 2, 3]),
            (false, 1, vec![1, 2, 3]),
            (false, 2, vec![1, 5, 3]),
            (false, 3, vec![1, 5, 3]),
            (true, 0, vec![6, 1, 4, 3]),
            (true, 3, vec![6, 1, 4, 3]),
        ] {
            let actual: Vec<_> = MarketColumn::for_view(detailed, tab)
                .iter()
                .map(|column| column.id())
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn heat_and_inflow_use_separate_sources_and_units() {
        let mut row = RankedRow {
            heat: Some(12500.25),
            net_inflow: Some(125000000.),
            ..RankedRow::default()
        };
        assert_eq!(MarketColumn::Heat.label(), "热度");
        assert_eq!(MarketColumn::Heat.text(&row), "12500.25");
        assert_eq!(MarketColumn::NetInflow.label(), "净流入");
        assert_eq!(MarketColumn::NetInflow.text(&row), "1.25亿");

        row.net_inflow = None;
        assert_eq!(MarketColumn::NetInflow.text(&row), "—");
        assert_eq!(MarketColumn::Heat.text(&row), "12500.25");
        row.heat = None;
        row.net_inflow = Some(-125000000.);
        assert_eq!(MarketColumn::Heat.text(&row), "—");
        assert_eq!(MarketColumn::NetInflow.text(&row), "-1.25亿");
    }

    #[test]
    fn every_numeric_column_keeps_missing_and_non_finite_last_in_both_directions() {
        let rows: Vec<_> = [
            ("missing", None),
            ("low", Some(-1.)),
            ("nan", Some(f64::NAN)),
            ("high", Some(2.)),
            ("positive-infinity", Some(f64::INFINITY)),
            ("negative-infinity", Some(f64::NEG_INFINITY)),
        ]
        .into_iter()
        .map(|(code, value)| RankedRow {
            code: code.into(),
            price: value,
            pct: value,
            net_inflow: value,
            year_pct: value,
            market_cap: value,
            heat: value,
            ..RankedRow::default()
        })
        .collect();
        for column in [
            MarketColumn::Pct,
            MarketColumn::NetInflow,
            MarketColumn::YearPct,
            MarketColumn::MarketCap,
            MarketColumn::Heat,
            MarketColumn::Price,
        ] {
            for descending in [false, true] {
                let mut sorted = rows.clone();
                sort_market_rows(&mut sorted, &[column], column.id(), descending);
                let expected_valid = if descending {
                    ["high", "low"]
                } else {
                    ["low", "high"]
                };
                assert_eq!(sorted[0].code, expected_valid[0]);
                assert_eq!(sorted[1].code, expected_valid[1]);
                assert_eq!(
                    sorted[2..]
                        .iter()
                        .map(|row| row.code.as_str())
                        .collect::<Vec<_>>(),
                    ["missing", "nan", "positive-infinity", "negative-infinity"],
                );
                for row in &sorted[2..] {
                    assert_eq!(column.text(row), "—");
                }
            }
        }
    }

    #[test]
    fn popularity_sort_does_not_use_a_hidden_inflow_column() {
        let mut rows = vec![
            RankedRow {
                code: "first".into(),
                heat: Some(5.),
                net_inflow: Some(1.),
                ..RankedRow::default()
            },
            RankedRow {
                code: "second".into(),
                heat: Some(2.),
                net_inflow: Some(10.),
                ..RankedRow::default()
            },
        ];
        let columns = MarketColumn::for_view(false, 2);
        sort_market_rows(&mut rows, columns, MarketColumn::NetInflow.id(), true);
        assert_eq!(rows[0].code, "first");
        sort_market_rows(&mut rows, columns, MarketColumn::Heat.id(), false);
        assert_eq!(rows[0].code, "second");
    }
}

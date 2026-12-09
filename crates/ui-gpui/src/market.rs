//! 市场总览与成分窗口。列表操作只发送应用命令，数据来自可订阅快照。
use crate::{AppView, charts, components::*};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{button::*, *},
    *,
};
use mystocks_application::ui::WindowKind;
use mystocks_application::ui::*;

impl AppView {
    pub(crate) fn render_market(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let market = self.snapshot.market.clone();
        let summary = &market.summary;
        let tabs = ["涨跌趋势", "涨跌分布", "涨跌停池"];
        let rank_tabs = ["行业", "概念", "小时人气", "今日人气"];
        let mut left = div().v_flex().h_full().flex_1().min_w_0().gap_4().child(
            div()
                .h_flex()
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
        left =
            match self.market_tab {
                0 => left.child(
                    div()
                        .flex_1()
                        .min_h(px(270.))
                        .rounded_lg()
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .child(charts::breadth_canvas(market.timeline.clone())),
                ),
                1 => {
                    let max = market
                        .distribution
                        .iter()
                        .map(|bucket| bucket.count)
                        .max()
                        .unwrap_or(1)
                        .max(1) as f32;
                    left.child(
                        section("全市场涨跌分布", cx)
                            .flex_1()
                            .when(market.distribution.is_empty(), |this| {
                                this.child(empty_state(
                                    "暂无分布数据",
                                    market
                                        .error
                                        .clone()
                                        .unwrap_or_else(|| "等待市场数据".into()),
                                    cx,
                                ))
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
                                                .w(px(75.))
                                                .text_xs()
                                                .text_color(rgb(MUTED))
                                                .child(bucket.label.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .h(px(15.))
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
                                                .text_right()
                                                .child(bucket.count.to_string()),
                                        )
                                },
                            )),
                    )
                }
                _ => {
                    let down = self.sort_column == 1;
                    let rows = if down {
                        &market.limit_down
                    } else {
                        &market.limit_up
                    };
                    left.child(
                        section("涨跌停池", cx)
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("limit-up-tab")
                                            .label(format!("涨停 {}", market.limit_up.len()))
                                            .small()
                                            .when(!down, |button| button.primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sort_column = 0;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("limit-down-tab")
                                            .label(format!("跌停 {}", market.limit_down.len()))
                                            .small()
                                            .when(down, |button| button.primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sort_column = 1;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .id("limit-pool-scroll")
                                    .flex_1()
                                    .overflow_y_scroll()
                                    .when(rows.is_empty(), |this| {
                                        this.child(empty_state(
                                            "暂无证券",
                                            "当前交易日的完整涨跌停数据尚未返回",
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
                                            .py_2()
                                            .gap_3()
                                            .border_b_1()
                                            .border_color(rgb(BORDER))
                                            .cursor_pointer()
                                            .child(div().w(px(110.)).child(row.name.clone()))
                                            .child(
                                                div().w(px(90.)).text_color(rgb(MUTED)).child(
                                                    row.code
                                                        .rsplit(':')
                                                        .next()
                                                        .unwrap_or(&row.code)
                                                        .to_string(),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .w(px(80.))
                                                    .text_color(price_color(row.pct))
                                                    .child(percent(row.pct)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .text_color(rgb(MUTED))
                                                    .child(row.reason.clone()),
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
        let right = section("市场热度", cx)
            .h_full()
            .w(px(390.))
            .min_h_0()
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    .children(rank_tabs.iter().enumerate().map(|(index, label)| {
                        Button::new(("rank-tab", index))
                            .label(*label)
                            .small()
                            .when(self.rank_tab == index, |button| button.primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rank_tab = index;
                                cx.notify();
                            }))
                    })),
            )
            .child(self.ranked_list(ranked, false, cx));
        let content =
            div()
                .v_flex()
                .flex_1()
                .min_h_0()
                .p_5()
                .gap_4()
                .child(
                    div()
                        .h_flex()
                        .gap_3()
                        .child(summary_card("上涨", count(summary.up), UP))
                        .child(summary_card("平盘", count(summary.flat), MUTED))
                        .child(summary_card("下跌", count(summary.down), DOWN))
                        .child(summary_card(
                            "涨停 / 跌停",
                            format!(
                                "{} / {}",
                                count(summary.limit_up),
                                count(summary.limit_down)
                            ),
                            TEXT,
                        ))
                        .child(summary_card("两市成交额", amount(summary.turnover), ACCENT)),
                )
                .child(
                    div()
                        .h_flex()
                        .gap_3()
                        .child(summary_card(
                            "昨日成交",
                            amount(summary.previous_turnover),
                            MUTED,
                        ))
                        .child(summary_card(
                            "成交增量",
                            amount(
                                summary
                                    .turnover
                                    .zip(summary.previous_turnover)
                                    .map(|(a, b)| a - b),
                            ),
                            TEXT,
                        ))
                        .child(summary_card("全天预测", amount(summary.forecast), TEXT)),
                )
                .when(!market.indexes.is_empty(), |this| {
                    this.child(
                        div().h_flex().gap_3().children(
                            market
                                .indexes
                                .iter()
                                .take(8)
                                .enumerate()
                                .map(|(index, row)| {
                                    let bridge = self.bridge.clone();
                                    let code = row.code.clone();
                                    let name = row.name.clone();
                                    div()
                                        .id(("market-index", index))
                                        .flex_1()
                                        .p_3()
                                        .rounded_md()
                                        .bg(rgb(PANEL))
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(MUTED))
                                                .child(row.name.clone()),
                                        )
                                        .child(div().h_flex().gap_2().mt_1().children(
                                            row.cells.iter().skip(2).take(2).map(|cell| {
                                                div()
                                                    .text_color(tone_color(cell.tone, cx))
                                                    .child(cell.text.clone())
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
                        ),
                    )
                })
                .child(
                    div()
                        .h_flex()
                        .items_stretch()
                        .flex_1()
                        .min_h_0()
                        .gap_4()
                        .child(left)
                        .child(right),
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
                    summary.updated_at.clone()
                },
                WindowKind::Market,
                &self.bridge,
                drag,
            ))
            .child(content)
            .when(market.error.is_some(), |this| {
                this.child(
                    div()
                        .px_5()
                        .py_2()
                        .text_color(rgb(0xe5b667))
                        .child(market.error.clone().unwrap_or_default()),
                )
            })
    }

    pub(crate) fn render_constituents(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let view = self.snapshot.constituents.clone();
        let bridge = self.bridge.clone();
        let code = view.code.clone();
        let name = view.name.clone();
        let drag = cx.listener(|_: &mut AppView, _: &MouseDownEvent, window, _| {
            crate::windows::start_window_drag(window)
        });
        base()
            .child(window_header(
                view.name.clone(),
                format!("{} 个成分 · 点击标题查看板块走势", view.rows.len()),
                WindowKind::Constituents,
                &self.bridge,
                drag,
            ))
            .child(
                div().px_5().py_2().child(
                    Button::new("board-chart")
                        .label("查看板块走势")
                        .small()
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
                        }),
                ),
            )
            .child(
                div()
                    .p_5()
                    .flex_1()
                    .min_h_0()
                    .child(self.ranked_list(view.rows, true, cx)),
            )
            .when(view.loading, |this| {
                this.child(
                    div()
                        .p_3()
                        .text_color(rgb(MUTED))
                        .child("正在加载成分行情…"),
                )
            })
            .when(view.error.is_some(), |this| {
                this.child(
                    div()
                        .p_3()
                        .text_color(rgb(UP))
                        .child(view.error.unwrap_or_default()),
                )
            })
    }

    fn ranked_list(
        &mut self,
        mut rows: Vec<RankedRow>,
        detailed: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.sort_column > 0 {
            rows.sort_by(|a, b| {
                let value = |row: &RankedRow| match self.sort_column {
                    2 => row.net_inflow,
                    3 => row.year_pct,
                    4 => row.market_cap,
                    _ => row.pct,
                };
                match (value(a), value(b)) {
                    (Some(a), Some(b)) => {
                        if self.sort_desc {
                            b.total_cmp(&a)
                        } else {
                            a.total_cmp(&b)
                        }
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    _ => std::cmp::Ordering::Equal,
                }
            });
        }
        let mut headers = div()
            .h_flex()
            .items_center()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(div().flex_1().text_color(rgb(MUTED)).child("证券"));
        for (index, label) in [(1, "涨跌幅"), (2, "净流入"), (3, "年涨幅")] {
            if detailed && index == 2 {
                continue;
            }
            headers = headers.child(
                Button::new(("rank-sort", index))
                    .label(label)
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.sort_column == index {
                            this.sort_desc = !this.sort_desc;
                        } else {
                            this.sort_column = index;
                            this.sort_desc = true;
                        }
                        cx.notify();
                    })),
            );
        }
        div()
            .v_flex()
            .flex_1()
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
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |this| {
                        this.child(empty_state("暂无排行", "连接成功后将显示服务端行情", cx))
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
                        div()
                            .id(("rank-row", index))
                            .v_flex()
                            .py_3()
                            .gap_1()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(
                                div()
                                    .h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .id(("rank-open", index))
                                            .flex_1()
                                            .min_w_0()
                                            .cursor_pointer()
                                            .v_flex()
                                            .child(
                                                div().font_weight(FontWeight::MEDIUM).child(
                                                    format!("{:02}  {}", index + 1, row.name),
                                                ),
                                            )
                                            .child(
                                                div().text_xs().text_color(rgb(MUTED)).child(
                                                    row.code
                                                        .rsplit(':')
                                                        .next()
                                                        .unwrap_or(&row.code)
                                                        .to_string(),
                                                ),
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
                                    )
                                    .child(
                                        div()
                                            .w(px(70.))
                                            .text_right()
                                            .text_color(price_color(row.pct))
                                            .child(percent(row.pct)),
                                    )
                                    .child(
                                        div().w(px(78.)).text_right().text_color(rgb(MUTED)).child(
                                            if detailed {
                                                amount(row.market_cap)
                                            } else {
                                                amount(row.net_inflow.or(row.heat))
                                            },
                                        ),
                                    )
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
                            )
                            .when(!row.tags.is_empty(), |this| {
                                this.child(
                                    div()
                                        .pl_5()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(row.tags.join(" · ")),
                                )
                            })
                    })),
            )
    }
}

fn summary_card(title: &str, value: String, color: u32) -> Div {
    div()
        .v_flex()
        .flex_1()
        .p_3()
        .gap_2()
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
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

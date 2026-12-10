use mystocks_domain::*;

#[test]
fn native_codes_and_old_market_mappings_are_stable() {
    for (raw, expected) in [
        ("TDX:MAIN:001:881319", "tdx:main:1:881319"),
        ("tdx:ex:49:02800", "tdx:ex:49:02800"),
        ("sh600519", "tdx:main:1:600519"),
        ("600519.SH", "tdx:main:1:600519"),
        ("sz000001", "tdx:main:0:000001"),
        ("000001", "tdx:main:0:000001"),
        ("bj920002", "tdx:main:2:920002"),
        ("0.920002", "tdx:main:2:920002"),
        ("2.920002", "tdx:main:2:920002"),
        ("HK700", "tdx:ex:31:00700"),
        ("00700.HK", "tdx:ex:31:00700"),
        ("116.00700", "tdx:ex:31:00700"),
        ("100.HSI", "tdx:ex:27:HSI"),
        ("124.hstech", "tdx:ex:27:HZ5017"),
        ("HSCEI", "tdx:ex:27:HSCEI"),
        ("113.m0", "tdx:ex:29:ML8"),
        ("114.au2612", "tdx:ex:30:AU2612"),
        ("115.SR0", "tdx:ex:28:SRL8"),
        ("8.IF0", "tdx:ex:47:IFL8"),
        ("133.USDCNH", "tdx:ex:10:USDCNH"),
    ] {
        let id = SecurityId::parse(raw).unwrap();
        assert_eq!(id.canonical(), expected, "{raw}");
        assert!(id.is_supported());
        assert_eq!(SecurityId::parse(expected).unwrap(), id);
    }
    for raw in [
        "tdx:ex:256:00700",
        "tdx:other:1:A",
        "tdx:main:1:a b",
        "tdx:main:1:",
        "sh123",
        "",
        "garbage",
        "HK123456",
    ] {
        assert!(SecurityId::parse(raw).is_err(), "{raw}");
    }
}

#[test]
fn unsupported_legacy_codes_are_preserved_and_not_routed() {
    for (raw, expected) in [
        ("BK0420", "90.BK0420"),
        ("90.bk0420", "90.BK0420"),
        ("100.SPX", "100.SPX"),
        ("999.UNKNOWN", "999.UNKNOWN"),
        ("XIN9", "100.XIN9"),
    ] {
        let result = migrate_legacy_code(raw).unwrap();
        assert_eq!(result.security.canonical(), expected);
        assert!(!result.supported);
        assert!(!result.security.supports_timeline());
        assert!(result.security.require_supported().is_err());
    }
    assert!(!migrate_legacy_code("tdx:main:1:600519").unwrap().changed);
    assert!(migrate_legacy_code("1.600519").unwrap().changed);
}

#[test]
fn stock_index_sector_and_hong_kong_classification() {
    let stock = SecurityId::parse("tdx:main:1:600519").unwrap();
    assert!(stock.is_cost_editable() && stock.has_opening_auction());
    for raw in [
        "1.000001",
        "1.000680",
        "tdx:main:1:000680",
        "0.399006",
        "1.000300",
    ] {
        let index = SecurityId::parse(raw).unwrap();
        assert!(index.is_predefined_index(), "{raw}");
        assert!(!index.is_cost_editable() && !index.has_opening_auction());
    }
    let board = SecurityId::parse("tdx:main:1:881319").unwrap();
    assert!(board.is_sector());
    assert!(!board.is_cost_editable());
    assert_eq!(timeline_market(&board), TimelineMarket::Sector);
    let hk = SecurityId::parse("tdx:ex:49:02800").unwrap();
    assert!(hk.is_hong_kong() && hk.is_cost_editable());
    assert_eq!(
        SecurityId::parse("2.920002").unwrap().price_limit_pct(),
        Some(30.0)
    );
    assert_eq!(
        SecurityId::parse("0.300750").unwrap().price_limit_pct(),
        Some(20.0)
    );
    assert_eq!(stock.price_limit_pct(), Some(10.0));
}

#[test]
fn predefined_indexes_cover_legacy_and_application_choices_without_stock_collisions() {
    for raw in [
        "tdx:main:1:000001",
        "tdx:main:0:399001",
        "tdx:main:0:399006",
        "tdx:main:1:000688",
        "tdx:main:1:000680",
        "tdx:main:1:000300",
        "tdx:main:0:399300",
        "tdx:main:1:000905",
        "tdx:main:1:000852",
        "tdx:main:1:000016",
        "tdx:ex:27:HSI",
        "tdx:ex:27:HSCEI",
        "tdx:ex:27:HZ5017",
        "1.000852",
        "sh000852",
        "1.000016",
        "sh000016",
        "0.399300",
        "100.HSI",
        "124.HSTECH",
        "100.XIN9",
    ] {
        let security = SecurityId::parse(raw).unwrap();
        assert!(security.is_predefined_index(), "{raw}");
        assert!(!security.is_cost_editable(), "{raw}");
        assert!(!security.has_opening_auction(), "{raw}");
        assert_eq!(security.price_limit_pct(), None, "{raw}");
        let mut quote = QuoteSnapshot::new(security);
        quote.rise_speed = Some(1.5);
        assert_eq!(quote.visible_rise_speed(), None, "{raw}");
    }
    for raw in [
        "tdx:main:0:000001",
        "tdx:main:0:000016",
        "tdx:main:0:000852",
    ] {
        let stock = SecurityId::parse(raw).unwrap();
        assert!(!stock.is_predefined_index(), "{raw}");
        assert!(stock.is_cost_editable(), "{raw}");
    }
    assert!(
        !SecurityId::parse("tdx:ex:1:000016")
            .unwrap()
            .is_predefined_index()
    );
}

#[test]
fn watchlist_preserves_only_unsupported_members_when_saving_filtered_edits() {
    let legacy = SecurityId::parse("90.BK0420").unwrap();
    let removed = SecurityId::parse("tdx:main:0:000001").unwrap();
    let added = SecurityId::parse("tdx:main:1:600519").unwrap();
    let previous = Watchlist::new(
        vec![
            WatchItem::new(legacy.clone(), "Legacy"),
            WatchItem::new(removed.clone(), "Active"),
        ],
        vec![StockGroup {
            name: "Mixed".into(),
            stock_codes: vec![legacy.clone(), removed.clone()],
        }],
    );
    let mut edited = Watchlist::new(
        vec![WatchItem::new(added.clone(), "New")],
        vec![StockGroup {
            name: "Mixed".into(),
            stock_codes: vec![added.clone()],
        }],
    );
    edited.preserve_unsupported_from(&previous);
    assert_eq!(edited.stocks.len(), 2);
    assert_eq!(edited.stocks[0].security, added);
    assert_eq!(edited.stocks[1].security, legacy);
    assert!(edited.groups[0].stock_codes.contains(&legacy));
    assert!(!edited.groups[0].stock_codes.contains(&removed));
    assert_eq!(edited.active_items().len(), 1);
}

#[test]
fn watchlist_normalizes_duplicates_costs_groups_and_ungrouped_selection() {
    let a = SecurityId::parse("600519").unwrap();
    let b = SecurityId::parse("000001").unwrap();
    let mut list = Watchlist::new(
        vec![
            WatchItem::new(a.clone(), ""),
            WatchItem {
                security: a.clone(),
                name: "Moutai".into(),
                cost: Some(10.0),
            },
            WatchItem::new(b.clone(), "Bank"),
        ],
        vec![
            StockGroup {
                name: " main ".into(),
                stock_codes: vec![a.clone(), a.clone()],
            },
            StockGroup {
                name: "main".into(),
                stock_codes: vec![a.clone()],
            },
        ],
    );
    assert_eq!(list.stocks.len(), 2);
    assert_eq!(list.stocks[0].name, "Moutai");
    assert_eq!(list.stocks[0].cost, Some(10.0));
    assert_eq!(list.groups.len(), 1);
    assert_eq!(list.groups[0].stock_codes.len(), 1);
    assert_eq!(list.ungrouped_items()[0].security, b);
    assert_eq!(list.items_for_group(Some("main"), false)[0].security, a);
    assert!(list.set_cost(&a, Some(f64::NAN)).is_err());
    list.set_cost(&a, None).unwrap();
    assert_eq!(list.get(&a).unwrap().cost, None);
    assert!(list.remove(&a));
    assert!(list.groups[0].stock_codes.is_empty());
}

#[test]
fn watch_item_normalizes_only_whitespace_and_its_own_canonical_placeholder() {
    let security = SecurityId::parse("tdx:main:1:688256").unwrap();
    for (raw, expected) in [
        ("", ""),
        (" \t\n ", ""),
        ("tdx:main:1:688256", ""),
        (" \ttdx:main:1:688256\n ", ""),
        ("  合成自选名  ", "合成自选名"),
        ("  688256  ", "688256"),
        (" tdx:main:1:600519 ", "tdx:main:1:600519"),
    ] {
        let mut item = WatchItem::new(security.clone(), raw);
        let custom = (!expected.is_empty()).then_some(expected);
        assert_eq!(item.custom_name(), custom, "{raw:?}");
        item.normalize();
        assert_eq!(item.name, expected, "{raw:?}");
        assert_eq!(item.custom_name(), custom, "{raw:?}");
        item.normalize();
        assert_eq!(item.name, expected, "normalization must be idempotent");
    }
}

#[test]
fn watch_item_display_uses_custom_then_market_then_symbol_without_changing_name() {
    let security = SecurityId::parse("tdx:main:1:688256").unwrap();
    for raw in ["", " \t ", " tdx:main:1:688256 "] {
        let item = WatchItem::new(security.clone(), raw);
        for (market_name, expected) in [
            (None, "688256"),
            (Some(""), "688256"),
            (Some(" \t\n "), "688256"),
            (Some("tdx:main:1:688256"), "688256"),
            (Some(" tdx:main:1:688256 "), "688256"),
            (Some("688256"), "688256"),
            (Some(" 688256 "), "688256"),
            (Some(" 合成市场名 "), "合成市场名"),
        ] {
            assert_eq!(item.display_name(market_name), expected, "{raw:?}");
            assert_eq!(item.name, raw);
        }
    }
    for (raw, expected) in [
        (" 合成自选名 ", "合成自选名"),
        (" 688256 ", "688256"),
        (" tdx:main:1:600519 ", "tdx:main:1:600519"),
    ] {
        let item = WatchItem::new(security.clone(), raw);
        assert_eq!(item.display_name(Some(" 合成市场名 ")), expected);
        assert_eq!(item.display_name(None), expected);
        assert_eq!(item.name, raw);
    }
    let hk = WatchItem::new(SecurityId::parse("tdx:ex:31:00700").unwrap(), "");
    assert_eq!(hk.display_name(None), "00700");
}

#[test]
fn watchlist_duplicate_names_fill_missing_values_and_protect_first_custom_name() {
    let security = SecurityId::parse("tdx:main:1:688256").unwrap();
    for (names, expected) in [
        (vec!["", " \t ", "tdx:main:1:688256"], ""),
        (vec!["", " 合成自选名 "], "合成自选名"),
        (vec![" tdx:main:1:688256 ", " 合成自选名 "], "合成自选名"),
        (vec!["", " 688256 ", "合成后续名"], "688256"),
        (
            vec!["合成首选名", "", "tdx:main:1:688256", "合成后续名"],
            "合成首选名",
        ),
    ] {
        let list = Watchlist::new(
            names
                .iter()
                .map(|name| WatchItem::new(security.clone(), *name))
                .collect(),
            vec![],
        );
        assert_eq!(list.stocks.len(), 1, "{names:?}");
        assert_eq!(list.stocks[0].name, expected, "{names:?}");
    }
}

#[test]
fn public_values_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<SecurityId>();
    check::<Config>();
    check::<QuoteSnapshot>();
    check::<QuotePatch>();
    check::<Watchlist>();
    check::<MarketBreadthSnapshot>();
    check::<HotRankItem>();
    check::<LimitPoolSnapshot>();
    check::<Timeline>();
    check::<KlineSeries>();
}

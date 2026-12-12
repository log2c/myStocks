//! MAC (通达信移动端) market protocols over the standard 7709 port.
//!
//! Three request families are covered:
//!
//! | Type   | Request                    | Reply |
//! |--------|----------------------------|-------|
//! | 0x122b | `MacQuotesRequest`         | [`MacQuotesReply`] — batch quotes with a dynamic field bitmap |
//! | 0x122c | `MacBoardQuotesRequest`    | [`MacQuotesReply`] — the same row layout for board members |
//! | 0x122e | `MacBarsRequest`           | [`MacBarsReply`] — daily/weekly/monthly K-lines |
//! | 0x123e | `MacTickChartsRequest`     | [`MacTickChartsReply`] — up to five sessions of minute ticks |
//!
//! MAC requests use prefix `0x01` and `control = 0x01`, exactly like ExHq. All
//! replies begin with a 20-byte field bitmap, then `total` (`u32`) and `count`
//! (`u16`). A quote row is 68 header bytes (market, code, name) followed by four
//! bytes per set bit. Frames arriving on a MAC connection may carry types such
//! as 0x1226 whose bodies are undocumented; callers must ignore those instead
//! of treating them as errors.

use std::collections::BTreeMap;

use chrono::NaiveDateTime;

use crate::protocol::common::{
    code_fixed, f32_at, frame, gbk, parse_date_time, u16_at, u32_at, EXTENDED_PREFIX,
};
use crate::protocol::Frame;
use crate::Result;

/// Batch quote request type.
pub const TYPE_QUOTES: u16 = 0x122b;
/// Board directory request type.
pub const TYPE_BOARD_LIST: u16 = 0x1231;
/// Board-member quote request type.
pub const TYPE_BOARD_QUOTES: u16 = 0x122c;
/// K-line request type.
pub const TYPE_BARS: u16 = 0x122e;
/// Multi-day minute-tick request type.
pub const TYPE_TICK_CHARTS: u16 = 0x123e;

/// Number of bytes in a dynamic-field bitmap.
pub const BITMAP_LEN: usize = 20;
/// Highest addressable dynamic-field bit.
pub const MAX_FIELD_BIT: u8 = 159;
/// Fixed prefix of one quote row: `u16` market, 22-byte code, 44-byte name.
pub const QUOTE_ROW_HEADER: usize = 68;

// Field bit numbers used by this crate's own aliases. Keep them in sync with
// [`FIELD_DEFINITIONS`].
pub const BIT_PRE_CLOSE: u8 = 0;
pub const BIT_OPEN: u8 = 1;
pub const BIT_HIGH: u8 = 2;
pub const BIT_LOW: u8 = 3;
pub const BIT_CLOSE: u8 = 4;
pub const BIT_VOLUME: u8 = 5;
pub const BIT_AMOUNT: u8 = 7;
pub const BIT_TOTAL_SHARES: u8 = 10;
pub const BIT_FLOAT_SHARES: u8 = 11;
pub const BIT_TOTAL_MARKET_CAP: u8 = 15;
pub const BIT_SERVER_DATE: u8 = 19;
pub const BIT_SERVER_TIME: u8 = 20;
pub const BIT_BOARD_STRENGTH: u8 = 22;
pub const BIT_TURNOVER: u8 = 27;
pub const BIT_DECIMALS: u8 = 31;
pub const BIT_LIMIT_UP: u8 = 32;
pub const BIT_LIMIT_DOWN: u8 = 33;
pub const BIT_SPEED: u8 = 37;
pub const BIT_AVERAGE: u8 = 38;
pub const BIT_MAIN_NET_AMOUNT: u8 = 56;
pub const BIT_YTD_PERCENT: u8 = 60;
pub const BIT_LIMIT_UP_COUNT: u8 = 93;
pub const BIT_LIMIT_DOWN_COUNT: u8 = 94;
pub const BIT_UP_COUNT: u8 = 136;
pub const BIT_DOWN_COUNT: u8 = 139;

/// How one dynamic field is decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldFormat {
    /// Four bytes read as a little-endian `u32`.
    UInt32,
    /// Four bytes read as a little-endian `i32`.
    Int32,
    /// Four bytes read as an IEEE-754 `f32`, widened to `f64`.
    Float32,
}

impl FieldFormat {
    /// Returns the wire tag of this format (`"uint32"`, `"int32"`, `"float32"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UInt32 => "uint32",
            Self::Int32 => "int32",
            Self::Float32 => "float32",
        }
    }
}

/// A known dynamic field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldDef {
    /// Bit index inside the 20-byte bitmap.
    pub bit: u8,
    /// Primary name; replies are keyed by this name.
    pub name: &'static str,
    /// Wire encoding.
    pub format: FieldFormat,
    /// Chinese description used for diagnostics.
    pub description: &'static str,
}

/// All documented dynamic fields, ascending by bit.
///
/// Bits not listed here are still decoded, as `u32`, under the name
/// `unknown_field_<bit>`; an unknown bit must never drop the rest of a row.
pub static FIELD_DEFINITIONS: &[FieldDef] = &[
    field(0, "pre_close", FieldFormat::Float32, "昨收"),
    field(1, "open", FieldFormat::Float32, "开盘价"),
    field(2, "high", FieldFormat::Float32, "最高价"),
    field(3, "low", FieldFormat::Float32, "最低价"),
    field(4, "close", FieldFormat::Float32, "收盘价"),
    field(5, "vol", FieldFormat::UInt32, "成交量"),
    field(6, "vol_ratio", FieldFormat::Float32, "量比"),
    field(7, "amount", FieldFormat::Float32, "总金额(元)"),
    field(8, "inside_volume", FieldFormat::UInt32, "内盘"),
    field(9, "outside_volume", FieldFormat::UInt32, "外盘"),
    field(10, "total_shares", FieldFormat::Float32, "总股数(单位万)"),
    field(11, "float_shares", FieldFormat::Float32, "流通股(单位万)"),
    field(12, "eps", FieldFormat::Float32, "每股收益"),
    field(13, "net_assets", FieldFormat::Float32, "净资产"),
    field(
        14,
        "security_type_price",
        FieldFormat::Float32,
        "证券类型价",
    ),
    field(
        15,
        "total_market_cap_ab",
        FieldFormat::Float32,
        "AB股总市值",
    ),
    field(16, "pe_dynamic", FieldFormat::Float32, "市盈率(动)"),
    field(17, "bid_price", FieldFormat::Float32, "买一价"),
    field(18, "ask_price", FieldFormat::Float32, "卖一价"),
    field(
        19,
        "server_update_date",
        FieldFormat::UInt32,
        "服务器更新日期 YYYYMMDD",
    ),
    field(
        20,
        "server_update_time",
        FieldFormat::UInt32,
        "服务器更新时间 HHMMSS",
    ),
    field(21, "lot_size_info", FieldFormat::UInt32, "未确定"),
    field(
        22,
        "board_strength",
        FieldFormat::Int32,
        "板块强度(涨跌家数差)",
    ),
    field(23, "dividend_yield", FieldFormat::Float32, "每股股息(元)"),
    field(24, "bid_volume", FieldFormat::UInt32, "买量"),
    field(25, "ask_volume", FieldFormat::UInt32, "卖量"),
    field(26, "last_volume", FieldFormat::UInt32, "现量"),
    field(27, "turnover", FieldFormat::Float32, "换手"),
    field(28, "industry", FieldFormat::UInt32, "行业分类代码"),
    field(29, "industry_change_up", FieldFormat::Float32, "行业涨跌幅"),
    field(30, "stock_tag_flags", FieldFormat::UInt32, "股票标签位图"),
    field(31, "decimal_point", FieldFormat::UInt32, "数据精度"),
    field(32, "buy_price_limit", FieldFormat::Float32, "涨停价"),
    field(33, "sell_price_limit", FieldFormat::Float32, "跌停价"),
    field(
        34,
        "price_decimal_info",
        FieldFormat::UInt32,
        "价格精度标志",
    ),
    field(
        35,
        "lot_size",
        FieldFormat::UInt32,
        "所属地区板块(A股)/每手股数(港股)",
    ),
    field(36, "pre_iopv", FieldFormat::Float32, "昨IOPV"),
    field(37, "speed_pct", FieldFormat::Float32, "涨速"),
    field(38, "avg_price", FieldFormat::Float32, "均价"),
    field(39, "iopv", FieldFormat::Float32, "IOPV"),
    field(
        40,
        "pre_reference_price",
        FieldFormat::Float32,
        "前参考价(美股适用)",
    ),
    field(
        41,
        "pre_reference_amount",
        FieldFormat::Float32,
        "前金额参考",
    ),
    field(
        42,
        "operating_revenue",
        FieldFormat::Float32,
        "营业收入(万)",
    ),
    field(43, "flag_kcb", FieldFormat::UInt32, "科创板标志"),
    field(44, "flag_bj", FieldFormat::UInt32, "北交所标志"),
    field(
        45,
        "circulating_capital",
        FieldFormat::Float32,
        "流通股本Z（单位：万股）",
    ),
    field(46, "after_hours_volume", FieldFormat::Int32, "盘后量"),
    field(47, "unknown_47", FieldFormat::Float32, "未知字段 47"),
    field(48, "pe_ttm", FieldFormat::Float32, "市盈率TTM"),
    field(49, "pe_static", FieldFormat::Float32, "市盈率静"),
    field(50, "unknown_50", FieldFormat::UInt32, "未知字段 50"),
    field(51, "unknown_51", FieldFormat::UInt32, "未知字段 51"),
    field(52, "unknown_52", FieldFormat::UInt32, "未知字段 52"),
    field(53, "unknown_53", FieldFormat::Float32, "未知字段 53"),
    field(54, "unknown_54", FieldFormat::Float32, "未知字段 54"),
    field(55, "index_metric", FieldFormat::Float32, "指数指标"),
    field(
        56,
        "main_net_amount",
        FieldFormat::Float32,
        "今日主力净流入",
    ),
    field(57, "bid_ask_ratio", FieldFormat::Float32, "委比"),
    field(58, "non_index_flag", FieldFormat::UInt32, "非指数标志"),
    field(59, "change_20d_pct", FieldFormat::Float32, "20日涨幅%"),
    field(60, "ytd_pct", FieldFormat::Float32, "年初至今%"),
    field(61, "unknown_61", FieldFormat::Float32, "未知字段 61"),
    field(62, "stock_class_code", FieldFormat::UInt32, "证券子分类码"),
    field(63, "percent_base", FieldFormat::UInt32, "百分比基底"),
    field(64, "mtd_pct", FieldFormat::Float32, "月初至今%"),
    field(65, "change_1y_pct", FieldFormat::Float32, "一年涨幅%"),
    field(66, "prev_change_pct", FieldFormat::Float32, "昨涨幅%"),
    field(67, "change_3d_pct", FieldFormat::Float32, "3日涨幅%"),
    field(68, "change_60d_pct", FieldFormat::Float32, "60日涨幅%"),
    field(69, "change_5d_pct", FieldFormat::Float32, "5日涨幅%"),
    field(70, "change_10d_pct", FieldFormat::Float32, "10日涨幅%"),
    field(71, "prev2_change_pct", FieldFormat::Float32, "前日涨幅%"),
    field(72, "bid2_price", FieldFormat::Float32, "买二价"),
    field(73, "ask2_price", FieldFormat::Float32, "卖二价"),
    field(
        74,
        "ah_code",
        FieldFormat::UInt32,
        "对应A/H股code,不足位数前面补0",
    ),
    field(
        75,
        "unknown_code",
        FieldFormat::UInt32,
        "少部分有数据,6位数字",
    ),
    field(76, "unknown_76", FieldFormat::Float32, "未知字段 76"),
    field(77, "unknown_77", FieldFormat::Float32, "未知字段 77"),
    field(78, "unknown_78", FieldFormat::Float32, "未知字段 78"),
    field(79, "unknown_79", FieldFormat::Float32, "未知字段 79"),
    field(80, "unknown_80", FieldFormat::Float32, "未知字段 80"),
    field(81, "unknown_81", FieldFormat::Float32, "未知字段 81"),
    field(82, "unknown_82", FieldFormat::Float32, "未知字段 82"),
    field(83, "unknown_83", FieldFormat::Float32, "未知字段 83"),
    field(84, "unknown_84", FieldFormat::Float32, "未知字段 84"),
    field(85, "unknown_85", FieldFormat::Float32, "未知字段 85"),
    field(86, "unknown_86", FieldFormat::Float32, "未知字段 86"),
    field(87, "open_amount", FieldFormat::Float32, "开盘金额(元)"),
    field(88, "annual_limit_up_days", FieldFormat::Int32, "年涨停天数"),
    field(89, "activity", FieldFormat::UInt32, "活跃度"),
    field(91, "dividend_yield_rate", FieldFormat::Float32, "股息率%"),
    field(92, "consecutive_up_days", FieldFormat::Int32, "连涨天"),
    field(
        93,
        "limit_up_count",
        FieldFormat::UInt32,
        "涨停数(板块) / 买二量(个股)",
    ),
    field(
        94,
        "limit_down_count",
        FieldFormat::UInt32,
        "跌停数(板块) / 卖二量(个股)",
    ),
    field(95, "industry_sub", FieldFormat::UInt32, "行业二级分类"),
    field(
        102,
        "auction_buy_limit",
        FieldFormat::Float32,
        "连续竞价买入上限",
    ),
    field(
        103,
        "auction_sell_limit",
        FieldFormat::Float32,
        "连续竞价卖出下限",
    ),
    field(104, "vol_speed_pct", FieldFormat::Float32, "量涨速%"),
    field(105, "short_turnover_pct", FieldFormat::Float32, "短换手%"),
    field(106, "amount_2m", FieldFormat::Float32, "2分钟金额(元)"),
    field(
        107,
        "main_net_amount_copy",
        FieldFormat::Float32,
        "今日主力净流入(副本)",
    ),
    field(108, "main_net_ratio", FieldFormat::Float32, "主力净比%"),
    field(109, "retail_net_amount", FieldFormat::Float32, "散户单增比"),
    field(
        110,
        "main_net_5m_amount",
        FieldFormat::Float32,
        "5分钟主力净额",
    ),
    field(
        111,
        "main_net_3d_amount",
        FieldFormat::Float32,
        "近三日主力净额",
    ),
    field(
        112,
        "main_net_5d_amount",
        FieldFormat::Float32,
        "近五日主力净额",
    ),
    field(
        113,
        "main_net_10d_amount",
        FieldFormat::Float32,
        "近十日主买金额(待确定)",
    ),
    field(
        114,
        "main_buy_net_amount",
        FieldFormat::Float32,
        "今日主买净额",
    ),
    field(115, "ddx", FieldFormat::Float32, "DDX"),
    field(116, "ddy", FieldFormat::Float32, "DDY"),
    field(117, "ddz", FieldFormat::Float32, "DDZ"),
    field(118, "ddf", FieldFormat::Float32, "DDF"),
    field(119, "stock_flag_a", FieldFormat::Float32, "个股标志位A"),
    field(
        120,
        "stock_flag_b",
        FieldFormat::Float32,
        "个股标志位B(副本)",
    ),
    field(122, "auction_vol_ratio", FieldFormat::Float32, "竞价昨比"),
    field(123, "prev_amount", FieldFormat::Float32, "昨成交额(元)"),
    field(
        125,
        "recent_indicator",
        FieldFormat::Float32,
        "近日指标提示",
    ),
    field(128, "bid3_price", FieldFormat::Float32, "买三价"),
    field(129, "bid4_price", FieldFormat::Float32, "买四价"),
    field(130, "bid5_price", FieldFormat::Float32, "买五价"),
    field(131, "ask3_price", FieldFormat::Float32, "卖三价"),
    field(132, "ask4_price", FieldFormat::Float32, "卖四价"),
    field(133, "ask5_price", FieldFormat::Float32, "卖五价"),
    field(134, "bid3_volume", FieldFormat::UInt32, "买三量"),
    field(135, "bid4_volume", FieldFormat::UInt32, "买四量"),
    field(
        136,
        "up_count",
        FieldFormat::UInt32,
        "上涨家数(板块) / 买五量(个股)",
    ),
    field(137, "ask3_volume", FieldFormat::UInt32, "卖三量"),
    field(138, "ask4_volume", FieldFormat::UInt32, "卖四量"),
    field(
        139,
        "down_count",
        FieldFormat::UInt32,
        "下跌家数(板块) / 卖五量(个股)",
    ),
    field(140, "bid_ask_diff", FieldFormat::Int32, "委差"),
    field(141, "change_up_type", FieldFormat::Int32, "封板状态"),
    field(142, "safety_score", FieldFormat::Float32, "安全分"),
    field(143, "highlight_count", FieldFormat::Float32, "亮点数"),
    field(
        144,
        "change_at_1000",
        FieldFormat::Float32,
        "日内涨幅% 10:00",
    ),
    field(
        145,
        "change_at_1030",
        FieldFormat::Float32,
        "日内涨幅% 10:30",
    ),
    field(
        146,
        "change_at_1100",
        FieldFormat::Float32,
        "日内涨幅% 11:00",
    ),
    field(
        147,
        "change_at_1130",
        FieldFormat::Float32,
        "日内涨幅% 11:30",
    ),
    field(
        148,
        "change_at_1330",
        FieldFormat::Float32,
        "日内涨幅% 13:30",
    ),
    field(
        149,
        "change_at_1400",
        FieldFormat::Float32,
        "日内涨幅% 14:00",
    ),
    field(
        150,
        "change_at_1430",
        FieldFormat::Float32,
        "日内涨幅% 14:30",
    ),
];

const fn field(
    bit: u8,
    name: &'static str,
    format: FieldFormat,
    description: &'static str,
) -> FieldDef {
    FieldDef {
        bit,
        name,
        format,
        description,
    }
}

/// Returns the definition for `bit`, if the field is documented.
pub fn field_definition(bit: u8) -> Option<&'static FieldDef> {
    FIELD_DEFINITIONS.iter().find(|def| def.bit == bit)
}

/// Returns the bit of the documented field named `name`.
pub fn field_bit(name: &str) -> Option<u8> {
    FIELD_DEFINITIONS
        .iter()
        .find(|def| def.name == name)
        .map(|def| def.bit)
}

/// A 20-byte dynamic-field bitmap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldBitmap([u8; BITMAP_LEN]);

impl FieldBitmap {
    /// Builds a bitmap from field bits; values above [`MAX_FIELD_BIT`] are ignored.
    pub fn from_bits(bits: impl IntoIterator<Item = u8>) -> Self {
        let mut bitmap = Self::default();
        for bit in bits {
            bitmap.insert(bit);
        }
        bitmap
    }

    /// Wraps a bitmap already in wire order.
    pub const fn from_bytes(bytes: [u8; BITMAP_LEN]) -> Self {
        Self(bytes)
    }

    /// Returns the raw wire bytes.
    pub const fn as_bytes(&self) -> &[u8; BITMAP_LEN] {
        &self.0
    }

    /// Sets one field bit; values above [`MAX_FIELD_BIT`] are ignored.
    pub fn insert(&mut self, bit: u8) {
        if bit <= MAX_FIELD_BIT {
            self.0[usize::from(bit) / 8] |= 1 << (bit % 8);
        }
    }

    /// Reports whether a field bit is set.
    pub fn contains(&self, bit: u8) -> bool {
        bit <= MAX_FIELD_BIT && self.0[usize::from(bit) / 8] & (1 << (bit % 8)) != 0
    }

    /// Iterates the set bits in ascending order.
    pub fn bits(&self) -> impl Iterator<Item = u8> + '_ {
        (0..=MAX_FIELD_BIT).filter(move |bit| self.contains(*bit))
    }

    /// Returns the documented fields of this bitmap, in bit order.
    pub fn active_fields(&self) -> Vec<&'static FieldDef> {
        self.bits().filter_map(field_definition).collect()
    }
}

/// One decoded dynamic value; the variant follows the field's wire format.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DynamicValue {
    /// A `uint32` field.
    UInt(u32),
    /// An `int32` field.
    Int(i32),
    /// A `float32` field widened to `f64`.
    Float(f64),
}

impl DynamicValue {
    /// Returns the value as `f64`, suitable for UI arithmetic.
    pub fn number(self) -> f64 {
        match self {
            Self::UInt(value) => f64::from(value),
            Self::Int(value) => f64::from(value),
            Self::Float(value) => value,
        }
    }
}

/// One quote row plus the fields the server actually filled in.
///
/// `values` is keyed by the field name from [`FIELD_DEFINITIONS`], with unknown
/// bits named `unknown_field_<bit>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacQuote {
    /// Wire market number (`0` Shenzhen, `1` Shanghai, `2` Beijing, ...).
    pub market: u16,
    /// Up to 22 ASCII bytes of security code.
    pub code: String,
    /// GBK name.
    pub name: String,
    /// Non-zero dynamic fields, in bit order.
    pub values: BTreeMap<&'static str, DynamicValue>,
}

/// Reply to a batch or board quote request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacQuotesReply {
    /// Bitmap echoed by the server; the wire order of `values` follows it.
    pub bitmap: FieldBitmap,
    /// Server-reported total, used by board paging.
    pub total: u32,
    /// Rows in this reply.
    pub count: u16,
    /// Decoded rows.
    pub quotes: Vec<MacQuote>,
}

/// Encodes a batch quote request.
///
/// `requested` filters the reply; an empty list is rejected because a bare
/// header would ask the server for its default field set.
pub fn frame_quotes(bitmap: FieldBitmap, stocks: &[(u16, &str)]) -> Result<Frame> {
    if stocks.is_empty() {
        return Err(crate::Error::InvalidData(
            "MAC quote request needs at least one symbol".into(),
        ));
    }
    let count = u16::try_from(stocks.len())
        .map_err(|_| crate::Error::InvalidData("too many MAC quote symbols".into()))?;
    let mut payload = Vec::with_capacity(22 + stocks.len() * 24);
    payload.extend_from_slice(bitmap.as_bytes());
    payload.extend_from_slice(&count.to_le_bytes());
    for (market, code) in stocks {
        payload.extend_from_slice(&market.to_le_bytes());
        payload.extend_from_slice(&code_fixed::<22>(code));
    }
    frame(EXTENDED_PREFIX, 0x01, TYPE_QUOTES, &payload)
}

/// Board-member quote request parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacBoardQuotesRequest {
    /// MAC board code, see [`mac_board_code`].
    pub board_code: u32,
    /// Sort key understood by the server; `14` is the default ranking order.
    pub sort_type: u16,
    /// Zero-based row offset.
    pub start: u32,
    /// Rows requested; the server caps this at 80.
    pub page_size: u8,
    /// `1` ascending, otherwise descending.
    pub sort_order: u8,
    /// Server filter flags; `0` means no filter.
    pub filter: u8,
    /// Requested fields.
    pub bitmap: FieldBitmap,
}

impl Default for MacBoardQuotesRequest {
    fn default() -> Self {
        Self {
            board_code: 0,
            sort_type: 14,
            start: 0,
            page_size: 80,
            sort_order: 1,
            filter: 0,
            bitmap: FieldBitmap::default(),
        }
    }
}

/// Encodes a board-member quote request.
///
/// Bit 17 of the bitmap carries the filter flags and bit 152 (byte 19, bit 0)
/// is always set, matching what the mobile client sends.
pub fn frame_board_quotes(request: MacBoardQuotesRequest) -> Result<Frame> {
    let page_size = if request.page_size == 0 {
        80
    } else {
        request.page_size
    };
    let sort_type = if request.sort_type == 0 {
        14
    } else {
        request.sort_type
    };
    let sort_order = if request.sort_order == 0 {
        1
    } else {
        request.sort_order
    };
    let mut bitmap = *request.bitmap.as_bytes();
    bitmap[17] = request.filter;
    bitmap[19] |= 1;
    let mut payload = Vec::with_capacity(43);
    payload.extend_from_slice(&request.board_code.to_le_bytes());
    payload.extend_from_slice(&[0u8; 9]);
    payload.extend_from_slice(&sort_type.to_le_bytes());
    payload.extend_from_slice(&request.start.to_le_bytes());
    payload.extend_from_slice(&u16::from(page_size).to_le_bytes());
    payload.push(sort_order);
    payload.push(0);
    payload.extend_from_slice(&bitmap);
    frame(EXTENDED_PREFIX, 0x01, TYPE_BOARD_QUOTES, &payload)
}

/// One row of the MAC board directory (`0x1231`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacBoard {
    /// Wire market number of the board itself.
    pub market: u16,
    /// Board code, e.g. `880001`.
    pub code: String,
    /// GBK board name.
    pub name: String,
    /// Board index price.
    pub price: f64,
    /// Board change speed.
    pub rise_speed: f64,
    /// Board previous close.
    pub previous_close: f64,
    /// Leading member, when the server includes one.
    pub leader: Option<MacQuote>,
}

/// Reply to a board directory request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacBoardListReply {
    /// Server-reported total across pages.
    pub total: u16,
    /// Boards in this page.
    pub boards: Vec<MacBoard>,
}

/// A board directory request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacBoardListRequest {
    /// Board family (`kind` in the application layer).
    pub board_type: u16,
    /// Zero-based row offset.
    pub start: u16,
    /// Rows requested; the server caps this at 150.
    pub count: u16,
    /// Server sort key; `0` keeps the server default.
    pub sort_type: u8,
    /// `0` descending, `1` ascending.
    pub sort_order: u8,
}

/// Encodes a board directory request.
pub fn frame_board_list(request: MacBoardListRequest) -> Result<Frame> {
    let count = if request.count == 0 {
        150
    } else {
        request.count
    };
    let mut payload = Vec::with_capacity(18);
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(&request.board_type.to_le_bytes());
    payload.push(request.sort_type);
    payload.push(if request.sort_order == 0 {
        0
    } else {
        request.sort_order
    });
    payload.extend_from_slice(&request.start.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&[0u8; 8]);
    frame(EXTENDED_PREFIX, 0x01, TYPE_BOARD_LIST, &payload)
}

/// Decodes a board directory reply.
///
/// The count field counts the two halves of a 160-byte record pair, so it is
/// halved; a reply whose count is already a row count is accepted as well.
pub fn decode_board_list(data: &[u8]) -> Result<MacBoardListReply> {
    let count_all = u16_at(data, 0)?;
    let total = u16_at(data, 2)?;
    let mut rows = usize::from(count_all) / 2;
    if rows == 0 && count_all > 0 {
        rows = usize::from(count_all);
    }
    let mut boards = Vec::with_capacity(rows);
    let mut pos = 4usize;
    for index in 0..rows {
        let row = data
            .get(pos..pos + 160)
            .ok_or_else(|| crate::Error::InvalidData(format!("truncated MAC board row {index}")))?;
        let leader_code = gbk(&row[82..88]);
        let leader = (!leader_code.is_empty()).then(|| MacQuote {
            market: u16_at(row, 80).unwrap_or_default(),
            code: leader_code,
            name: gbk(&row[104..148]),
            values: [
                (
                    "close",
                    DynamicValue::Float(f32_at(row, 148).unwrap_or_default()),
                ),
                (
                    "speed_pct",
                    DynamicValue::Float(f32_at(row, 152).unwrap_or_default()),
                ),
                (
                    "pre_close",
                    DynamicValue::Float(f32_at(row, 156).unwrap_or_default()),
                ),
            ]
            .into_iter()
            .collect(),
        });
        boards.push(MacBoard {
            market: u16_at(row, 0)?,
            code: gbk(&row[2..8]),
            name: gbk(&row[24..68]),
            price: f32_at(row, 68)?,
            rise_speed: f32_at(row, 72)?,
            previous_close: f32_at(row, 76)?,
            leader,
        });
        pos += 160;
    }
    Ok(MacBoardListReply { total, boards })
}

/// One entry of a plain board membership list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacBoardMember {
    /// Wire market number.
    pub market: u16,
    /// Six-byte security code.
    pub code: String,
    /// GBK name.
    pub name: String,
}

/// Reply to a plain board membership request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacBoardMembersReply {
    /// GBK board name echoed in the header.
    pub name: String,
    /// Server-reported member total, used for paging.
    pub total: u32,
    /// Members in this page.
    pub members: Vec<MacBoardMember>,
}

/// Encodes a plain board membership request, sharing the `0x122c` type with the
/// quote variant but with a 43-byte body that omits the field bitmap.
pub fn frame_board_members(
    board_code: u32,
    sort_type: u16,
    start: u32,
    page_size: u8,
    sort_order: u16,
) -> Result<Frame> {
    let mut payload = Vec::with_capacity(43);
    payload.extend_from_slice(&board_code.to_le_bytes());
    payload.extend_from_slice(&[0u8; 9]);
    payload.extend_from_slice(&(if sort_type == 0 { 14 } else { sort_type }).to_le_bytes());
    payload.extend_from_slice(&start.to_le_bytes());
    payload.push(if page_size == 0 { 80 } else { page_size });
    payload.push(0);
    payload.extend_from_slice(&(if sort_order == 0 { 1 } else { sort_order }).to_le_bytes());
    payload.extend_from_slice(&[0u8; 21]);
    frame(EXTENDED_PREFIX, 0x01, TYPE_BOARD_QUOTES, &payload)
}

/// Decodes a plain board membership reply.
pub fn decode_board_members(data: &[u8]) -> Result<MacBoardMembersReply> {
    if data.len() < 26 {
        return Err(crate::Error::InvalidData(format!(
            "MAC board members reply is {} bytes, need at least 26",
            data.len()
        )));
    }
    let total = u32_at(data, 20)?;
    let count = u16_at(data, 24)?;
    let mut members = Vec::with_capacity(usize::from(count));
    let mut pos = 26usize;
    for index in 0..usize::from(count) {
        let row = data.get(pos..pos + 68).ok_or_else(|| {
            crate::Error::InvalidData(format!("truncated MAC board member {index}"))
        })?;
        members.push(MacBoardMember {
            market: u16_at(row, 0)?,
            code: gbk(&row[2..8]),
            name: gbk(&row[24..40]),
        });
        pos += 68;
    }
    Ok(MacBoardMembersReply {
        name: gbk(&data[16..20]),
        total,
        members,
    })
}

/// Maps a board symbol to the MAC numeric board code.
///
/// `880xxx`/`881xxx` boards use the `20000` range, Shanghai `000xxx` uses
/// `31000`, Shenzhen `399xxx` starts at `30000`, Beijing `899xxx` at `32000`
/// and `US`/`HK` boards use `30000`/`20000` plus their number.
pub fn mac_board_code(symbol: &str) -> Result<u32> {
    let symbol = symbol.trim();
    let parse = || -> Result<u32> {
        symbol
            .parse::<u32>()
            .map_err(|_| crate::Error::InvalidData(format!("invalid MAC board symbol {symbol:?}")))
    };
    if let Some(rest) = symbol.strip_prefix("US") {
        return rest
            .parse::<u32>()
            .map(|value| value + 30_000)
            .map_err(|_| {
                crate::Error::InvalidData(format!("invalid MAC board symbol {symbol:?}"))
            });
    }
    if let Some(rest) = symbol.strip_prefix("HK") {
        return rest
            .parse::<u32>()
            .map(|value| value + 20_000)
            .map_err(|_| {
                crate::Error::InvalidData(format!("invalid MAC board symbol {symbol:?}"))
            });
    }
    let value = parse()?;
    if symbol.starts_with("399") {
        value.checked_sub(369_000)
    } else if symbol.starts_with("899") {
        value.checked_sub(867_000)
    } else if symbol.starts_with("88") {
        value.checked_sub(860_000)
    } else if symbol.starts_with("000") {
        value.checked_add(31_000)
    } else {
        Some(value)
    }
    .ok_or_else(|| crate::Error::InvalidData(format!("invalid MAC board symbol {symbol:?}")))
}

/// Decodes a quote-family reply (`0x122b` and `0x122c` share the layout).
pub fn decode_quotes(data: &[u8]) -> Result<MacQuotesReply> {
    let mut bitmap = [0u8; BITMAP_LEN];
    bitmap.copy_from_slice(
        data.get(..BITMAP_LEN).ok_or_else(|| {
            crate::Error::InvalidData("MAC reply is shorter than its bitmap".into())
        })?,
    );
    let bitmap = FieldBitmap::from_bytes(bitmap);
    let total = u32_at(data, 20)?;
    let count = u16_at(data, 24)?;
    let fields: Vec<&'static FieldDef> = bitmap.active_fields();
    let row_len = QUOTE_ROW_HEADER + fields.len() * 4;
    let mut quotes = Vec::with_capacity(usize::from(count));
    let mut pos = 26usize;
    for index in 0..usize::from(count) {
        let row = data
            .get(pos..pos + row_len)
            .ok_or_else(|| crate::Error::InvalidData(format!("truncated MAC quote row {index}")))?;
        let mut values = BTreeMap::new();
        let mut field_pos = QUOTE_ROW_HEADER;
        for def in &fields {
            let value = match def.format {
                FieldFormat::UInt32 => DynamicValue::UInt(u32_at(row, field_pos)?),
                FieldFormat::Int32 => DynamicValue::Int(u32_at(row, field_pos)? as i32),
                FieldFormat::Float32 => DynamicValue::Float(f32_at(row, field_pos)?),
            };
            values.insert(def.name, value);
            field_pos += 4;
        }
        quotes.push(MacQuote {
            market: u16_at(row, 0)?,
            code: gbk(&row[2..24]),
            name: gbk(&row[24..QUOTE_ROW_HEADER]),
            values,
        });
        pos += row_len;
    }
    Ok(MacQuotesReply {
        bitmap,
        total,
        count,
        quotes,
    })
}

/// One K-line bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MacBar {
    /// Trade date as `YYYYMMDD`.
    pub date: u32,
    /// Seconds since midnight for intraday periods; `86400` markers appear on
    /// daily bars.
    pub seconds: u32,
    /// Market-local timestamp when the bar closes.
    pub time: Option<NaiveDateTime>,
    /// Open in yuan.
    pub open: f64,
    /// High in yuan.
    pub high: f64,
    /// Low in yuan.
    pub low: f64,
    /// Close in yuan.
    pub close: f64,
    /// Turnover in yuan.
    pub amount: f64,
    /// Volume in the server's own lots scale.
    pub volume: f64,
    /// Float shares (万股) carried on each bar.
    pub float_shares: f64,
    /// Previous bar close, used to compute the change; zero on the marker row.
    pub previous_close: f64,
}

/// A MAC K-line request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacBarsRequest {
    /// Wire market number.
    pub market: u16,
    /// Period code sent to the server (`4` day, `5` week, `6` month).
    pub period: u16,
    /// Offset from the newest bar.
    pub start: u32,
    /// Bars requested; servers cap a reply near 700 rows.
    pub count: u16,
    /// Adjustment: `0` none, `1` forward, `2` backward.
    pub adjustment: u16,
    /// The template flag at wire byte 30. `1`, what the mobile client sends,
    /// makes the server prepend a previous-close marker row; `0` asks for
    /// exactly `count` bars.
    pub template: u8,
}

impl MacBarsRequest {
    /// A request for `count` bars using the server's own page template.
    ///
    /// This is what the vendor client sends: `template = 1` prepends the
    /// previous-close marker, so a page of `n` requested bars returns `n + 1`
    /// rows. Choose it when change percent should be derived from the server.
    pub fn new(market: u16, period: u16, start: u32, count: u16, adjustment: u16) -> Self {
        Self {
            market,
            period,
            start,
            count,
            adjustment,
            template: 1,
        }
    }

    /// A request for exactly `count` bars, without the marker row.
    ///
    /// The caller must supply the previous close itself; myStocks uses the
    /// prior page's last bar.
    pub fn exact(market: u16, period: u16, start: u32, count: u16, adjustment: u16) -> Self {
        Self {
            market,
            period,
            start,
            count,
            adjustment,
            template: 0,
        }
    }
}

/// Encodes a K-line request.
pub fn frame_bars(request: MacBarsRequest, code: &str) -> Result<Frame> {
    let mut payload = Vec::with_capacity(46);
    payload.extend_from_slice(&request.market.to_le_bytes());
    payload.extend_from_slice(&code_fixed::<22>(code));
    payload.extend_from_slice(&request.period.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&request.start.to_le_bytes());
    payload.extend_from_slice(&request.count.to_le_bytes());
    payload.extend_from_slice(&request.adjustment.to_le_bytes());
    payload.extend_from_slice(&[request.template, 1, 0, 1]);
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&[0u8; 4]);
    frame(EXTENDED_PREFIX, 0x01, TYPE_BARS, &payload)
}

/// A K-line reply.
///
/// When [`MacBarsRequest::template`] is `1` the server prepends a
/// previous-close marker row, which is removed here; its close becomes the
/// reference for the first real bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacBarsReply {
    /// Wire market number echoed by the server.
    pub market: u16,
    /// Security code echoed by the server.
    pub code: String,
    /// Period code echoed by the server.
    pub period: u8,
    /// Offset echoed by the server.
    pub start: u32,
    /// Bars after removing any marker row.
    pub bars: Vec<MacBar>,
    /// Latest snapshot carried after the bars.
    pub snapshot: Option<MacSnapshot>,
}

/// Instrument snapshot that trails MAC tick-chart and K-line replies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacSnapshot {
    /// GBK name.
    pub name: String,
    /// Price decimals.
    pub decimals: u8,
    /// Category code.
    pub category: u16,
    /// Volume unit multiplier.
    pub volume_unit: f64,
    /// Server update time.
    pub updated_at: Option<NaiveDateTime>,
    /// Previous close.
    pub previous_close: f64,
    /// Open.
    pub open: f64,
    /// High.
    pub high: f64,
    /// Low.
    pub low: f64,
    /// Last price.
    pub close: f64,
    /// Volume, as a full little-endian `u32`.
    pub volume: u32,
    /// Turnover in yuan.
    pub amount: f64,
    /// Turnover rate.
    pub turnover: f64,
    /// Average price.
    pub avg: f64,
    /// Industry code.
    pub industry: u32,
}

impl MacSnapshot {
    /// Returns `true` when the server left the block empty.
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.close == 0.0
    }
}

/// Decodes a K-line reply.
pub fn decode_bars(data: &[u8]) -> Result<MacBarsReply> {
    if data.len() < 33 {
        return Err(crate::Error::InvalidData(format!(
            "MAC K-line reply is {} bytes, need at least 33",
            data.len()
        )));
    }
    let market = u16_at(data, 0)?;
    let code = gbk(&data[2..14]);
    let period = data[24];
    let rows = usize::from(u16_at(data, 27)?);
    let start = u32_at(data, 29)?;
    let mut pos = 33usize;
    let mut bars = Vec::with_capacity(rows);
    let mut previous_close = 0.0;
    for index in 0..rows {
        let row = data.get(pos..pos + 36).ok_or_else(|| {
            crate::Error::InvalidData(format!("truncated MAC K-line row {index}"))
        })?;
        pos += 36;
        let date = u32_at(row, 0)?;
        let seconds = u32_at(row, 4)?;
        let bar = MacBar {
            date,
            seconds,
            time: bar_time(date, seconds),
            open: f32_at(row, 8)?,
            high: f32_at(row, 12)?,
            low: f32_at(row, 16)?,
            close: f32_at(row, 20)?,
            amount: f32_at(row, 24)?,
            volume: f32_at(row, 28)?,
            float_shares: f32_at(row, 32)?,
            previous_close,
        };
        bars.push(bar);
        previous_close = bar.close;
    }
    Ok(MacBarsReply {
        market,
        code,
        period,
        start,
        bars,
        snapshot: decode_snapshot(data, pos),
    })
}

fn bar_time(date: u32, seconds: u32) -> Option<NaiveDateTime> {
    let date = crate::protocol::common::parse_date(date)?;
    if seconds < 86_400 {
        date.and_hms_opt(seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        None
    }
}

/// One minute of one session in a tick-chart reply.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MacTick {
    /// Minutes since midnight; futures night sessions can exceed `1440`.
    pub minute: u16,
    /// Latest price.
    pub price: f64,
    /// Average price.
    pub average: f64,
    /// Full little-endian `u32`: low 16 bits volume, high 16 bits vendor data.
    pub volume: u32,
}

/// A MAC tick-chart request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacTickChartsRequest {
    /// Wire market number.
    pub market: u16,
    /// `YYYYMMDD` of the requested session; zero asks for the latest.
    pub date: u32,
    /// Sessions requested, `1..=5`.
    pub days: u16,
}

/// Encodes a multi-day tick-chart request.
pub fn frame_tick_charts(request: MacTickChartsRequest, code: &str) -> Result<Frame> {
    if request.days == 0 || request.days > 5 {
        return Err(crate::Error::InvalidData(
            "MAC tick charts request one to five sessions".into(),
        ));
    }
    let mut payload = Vec::with_capacity(38);
    payload.extend_from_slice(&request.market.to_le_bytes());
    payload.extend_from_slice(&code_fixed::<22>(code));
    payload.extend_from_slice(&request.date.to_le_bytes());
    payload.extend_from_slice(&request.days.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&[0u8; 6]);
    frame(EXTENDED_PREFIX, 0x01, TYPE_TICK_CHARTS, &payload)
}

/// A tick-chart reply.
///
/// `ticks` keeps the unsplit stream because a session boundary is only visible
/// from a non-increasing minute value; session dates and previous closes come
/// from the five fixed header slots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MacTickChartsReply {
    /// Wire market number echoed by the server.
    pub market: u16,
    /// Security code echoed by the server.
    pub code: String,
    /// Session dates as `YYYYMMDD`, `0` for unused slots.
    pub dates: [u32; 5],
    /// Previous close for each session slot.
    pub previous_closes: [f64; 5],
    /// Sessions advertised in the header.
    pub server_sessions: u16,
    /// Page size echoed by the server.
    pub page_size: u16,
    /// Ticks returned.
    pub total: u16,
    /// Unsplit tick stream in wire order.
    pub ticks: Vec<MacTick>,
    /// Latest snapshot carried after the ticks.
    pub snapshot: Option<MacSnapshot>,
}

/// Decodes a tick-chart reply.
pub fn decode_tick_charts(data: &[u8]) -> Result<MacTickChartsReply> {
    if data.len() < 71 {
        return Err(crate::Error::InvalidData(format!(
            "MAC tick-chart reply is {} bytes, need at least 71",
            data.len()
        )));
    }
    let mut dates = [0u32; 5];
    let mut previous_closes = [0f64; 5];
    let mut session = 0usize;
    while session < 5 {
        dates[session] = u32_at(data, 24 + session * 4)?;
        previous_closes[session] = f32_at(data, 44 + session * 4)?;
        session += 1;
    }
    let server_sessions = u16_at(data, 64)?;
    let page_size = u16_at(data, 67)?;
    let total = u16_at(data, 69)?;
    let mut ticks = Vec::with_capacity(usize::from(total));
    let mut pos = 71usize;
    for index in 0..usize::from(total) {
        let row = data
            .get(pos..pos + 14)
            .ok_or_else(|| crate::Error::InvalidData(format!("truncated MAC tick {index}")))?;
        ticks.push(MacTick {
            minute: u16_at(row, 0)?,
            price: f32_at(row, 2)?,
            average: f32_at(row, 6)?,
            volume: u32::from(u16_at(row, 10)?) | (u32::from(u16_at(row, 12)?) << 16),
        });
        pos += 14;
    }
    Ok(MacTickChartsReply {
        market: u16_at(data, 0)?,
        code: gbk(&data[2..24]),
        dates,
        previous_closes,
        server_sessions,
        page_size,
        total,
        ticks,
        snapshot: decode_snapshot(data, pos),
    })
}

/// Decodes the 120-byte snapshot block when the server appended one.
fn decode_snapshot(data: &[u8], pos: usize) -> Option<MacSnapshot> {
    if pos + 120 > data.len() {
        return None;
    }
    let snapshot = MacSnapshot {
        name: gbk(&data[pos..pos + 44]),
        decimals: data[pos + 44],
        category: u16_at(data, pos + 45).ok()?,
        volume_unit: f32_at(data, pos + 47).ok()?,
        updated_at: parse_date_time(u32_at(data, pos + 56).ok()?, u32_at(data, pos + 60).ok()?),
        previous_close: f32_at(data, pos + 64).ok()?,
        open: f32_at(data, pos + 68).ok()?,
        high: f32_at(data, pos + 72).ok()?,
        low: f32_at(data, pos + 76).ok()?,
        close: f32_at(data, pos + 80).ok()?,
        volume: u32_at(data, pos + 88).ok()?,
        amount: f32_at(data, pos + 92).ok()?,
        turnover: f32_at(data, pos + 108).ok()?,
        avg: f32_at(data, pos + 112).ok()?,
        industry: u32_at(data, pos + 116).ok()?,
    };
    Some(snapshot)
}

/// Formats a session date (`YYYYMMDD`) as `YYYY-MM-DD`.
pub fn format_session_date(raw: u32) -> String {
    match crate::protocol::common::parse_date(raw) {
        Some(date) => date.format("%Y-%m-%d").to_string(),
        None => String::new(),
    }
}

/// Builds a market-local timestamp for a tick minute.
///
/// Night-session minutes past 23:59 belong to the next natural day, so they
/// deliberately roll over instead of clamping.
pub fn tick_time(date: u32, minute: u16) -> Option<NaiveDateTime> {
    let date = crate::protocol::common::parse_date(date)?;
    // Add the minute as a duration so hour fields stay in 0..24 and only whole
    // days overflow into the following date.
    date.and_hms_opt(0, 0, 0)?
        .checked_add_signed(chrono::Duration::minutes(i64::from(minute)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(market: u16, code: &str, name: &str, fields: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&market.to_le_bytes());
        let mut padded = [0u8; 22];
        let bytes = code.as_bytes();
        padded[..bytes.len()].copy_from_slice(bytes);
        out.extend_from_slice(&padded);
        let mut label = [0u8; 44];
        let bytes = name.as_bytes();
        label[..bytes.len()].copy_from_slice(bytes);
        out.extend_from_slice(&label);
        for value in fields {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn quotes_body(bitmap: [u8; 20], rows: Vec<Vec<u8>>) -> Vec<u8> {
        let mut body = bitmap.to_vec();
        body.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        body.extend_from_slice(&(rows.len() as u16).to_le_bytes());
        for row in rows {
            body.extend_from_slice(&row);
        }
        body
    }

    #[test]
    fn quote_rows_follow_bitmap_order_and_field_formats() {
        let bits = [
            BIT_PRE_CLOSE,
            BIT_CLOSE,
            BIT_VOLUME,
            BIT_SPEED,
            BIT_SERVER_DATE,
            BIT_BOARD_STRENGTH,
        ];
        let bitmap = FieldBitmap::from_bits(bits);
        assert_eq!(bitmap.bits().count(), bits.len());
        // Wire order follows ascending bit order: 0, 4, 5, 19, 22, 37.
        let fields = [
            f32_bits(10.0),
            f32_bits(11.5),
            70_000,
            20_261_212,
            (-15i32) as u32,
            f32_bits(1.25),
        ];
        let body = quotes_body(
            *bitmap.as_bytes(),
            vec![row(1, "600519", "贵州茅台", &fields)],
        );
        let reply = decode_quotes(&body).unwrap();
        assert_eq!(reply.count, 1);
        assert_eq!(reply.bitmap, bitmap);
        let quote = &reply.quotes[0];
        assert_eq!(quote.code, "600519");
        assert_eq!(quote.values["pre_close"], DynamicValue::Float(10.0));
        assert_eq!(quote.values["close"], DynamicValue::Float(11.5));
        assert_eq!(quote.values["vol"], DynamicValue::UInt(70_000));
        assert_eq!(quote.values["speed_pct"], DynamicValue::Float(1.25));
        assert_eq!(
            quote.values["server_update_date"],
            DynamicValue::UInt(20_261_212)
        );
        assert_eq!(quote.values["board_strength"], DynamicValue::Int(-15));
    }

    #[test]
    fn undocumented_bits_stay_addressable_without_shifting_known_fields() {
        let bitmap = FieldBitmap::from_bits([BIT_CLOSE, 90, 126]);
        let body = quotes_body(
            *bitmap.as_bytes(),
            vec![row(0, "000001", "平安银行", &[f32_bits(9.5), 7, 8])],
        );
        let reply = decode_quotes(&body).unwrap();
        let quote = &reply.quotes[0];
        assert_eq!(quote.values["close"], DynamicValue::Float(9.5));
        assert_eq!(
            reply.bitmap.active_fields().len(),
            1,
            "bits 90 and 126 have no definition"
        );
        assert_eq!(
            field_bit("close"),
            Some(BIT_CLOSE),
            "documented fields keep their bit"
        );
    }

    #[test]
    fn quotes_reject_truncated_rows_instead_of_silently_dropping_them() {
        let bitmap = FieldBitmap::from_bits([BIT_CLOSE]);
        let mut body = quotes_body(*bitmap.as_bytes(), vec![row(1, "600519", "x", &[1])]);
        body.truncate(body.len() - 2);
        assert!(decode_quotes(&body).is_err());
        assert!(decode_quotes(&[0u8; 10]).is_err());
    }

    #[test]
    fn board_quotes_set_filter_and_tail_bits() {
        let request = MacBoardQuotesRequest {
            board_code: 20_001,
            filter: 0b0110,
            bitmap: FieldBitmap::from_bits([BIT_CLOSE]),
            ..Default::default()
        };
        let frame = frame_board_quotes(request).unwrap();
        assert_eq!(frame.prefix, EXTENDED_PREFIX);
        assert_eq!(frame.r#type, TYPE_BOARD_QUOTES);
        assert_eq!(frame.data.len(), 43);
        // header: board u32 + 9 reserved + sort u16 + start u32 + size u16 + order + zero
        let bitmap_offset = 4 + 9 + 2 + 4 + 2 + 1 + 1;
        assert_eq!(frame.data[bitmap_offset + 17], 0b0110);
        assert_eq!(frame.data[bitmap_offset + 19] & 1, 1);
        assert_eq!(&frame.data[..4], &20_001u32.to_le_bytes());
        assert_eq!(&frame.data[13..15], &14u16.to_le_bytes());
    }

    #[test]
    fn invalid_board_codes_are_rejected() {
        assert_eq!(mac_board_code("880001").unwrap(), 20_001);
        assert_eq!(mac_board_code("399001").unwrap(), 30_001);
        assert_eq!(mac_board_code("899050").unwrap(), 32_050);
        assert_eq!(mac_board_code("000001").unwrap(), 31_001);
        assert_eq!(mac_board_code("US123").unwrap(), 30_123);
        assert!(mac_board_code("abc").is_err());
    }

    fn bars_body(rows: &[(u32, f64)]) -> Vec<u8> {
        let mut body = vec![0u8; 33];
        body[0..2].copy_from_slice(&1u16.to_le_bytes());
        body[2..8].copy_from_slice(b"600519");
        body[24] = 4;
        body[27..29].copy_from_slice(&(rows.len() as u16).to_le_bytes());
        for (date, close) in rows {
            let mut bar = vec![0u8; 36];
            bar[0..4].copy_from_slice(&date.to_le_bytes());
            bar[4..8].copy_from_slice(&86_400u32.to_le_bytes());
            for offset in [8, 12, 16] {
                bar[offset..offset + 4].copy_from_slice(&10.0f32.to_le_bytes());
            }
            bar[20..24].copy_from_slice(&(*close as f32).to_le_bytes());
            for offset in [24, 28, 32] {
                bar[offset..offset + 4].copy_from_slice(&1_000.0f32.to_le_bytes());
            }
            body.extend_from_slice(&bar);
        }
        body
    }

    #[test]
    fn bars_report_every_row_and_chain_previous_closes() {
        let reply = decode_bars(&bars_body(&[
            (20_261_014, 10.0),
            (20_261_015, 11.0),
            (20_261_016, 12.0),
        ]))
        .unwrap();
        assert_eq!(reply.market, 1);
        assert_eq!(reply.code, "600519");
        assert_eq!(reply.period, 4);
        assert_eq!(reply.bars.len(), 3);
        assert_eq!(reply.bars[0].previous_close, 0.0);
        assert_eq!(reply.bars[1].previous_close, 10.0);
        assert_eq!(reply.bars[2].previous_close, 11.0);
        assert_eq!(reply.bars[2].date, 20_261_016);
        assert!(reply.bars[0].time.is_none(), "86400 is a daily marker");
        assert!(reply.snapshot.is_none());
    }

    #[test]
    fn template_flag_selects_marker_row_or_exact_page() {
        let templated = frame_bars(MacBarsRequest::new(1, 4, 0, 2, 0), "600519").unwrap();
        let exact = frame_bars(MacBarsRequest::exact(1, 4, 0, 2, 0), "600519").unwrap();
        assert_eq!(templated.data.len(), 46);
        // Payload: market u16, code 22, period u16, times u16, start u32,
        // count u16, adjust u16, then template/template2/template3/template4.
        let template = 2 + 22 + 2 + 2 + 4 + 2 + 2;
        assert_eq!(templated.data[template], 1);
        assert_eq!(exact.data[template], 0);
    }

    #[test]
    fn tick_charts_keep_the_unsplit_stream_and_full_volume_word() {
        let mut body = vec![0u8; 71];
        body[0..2].copy_from_slice(&1u16.to_le_bytes());
        body[2..8].copy_from_slice(b"600519");
        body[24..28].copy_from_slice(&20261212u32.to_le_bytes());
        body[44..48].copy_from_slice(&10.0f32.to_le_bytes());
        body[64..66].copy_from_slice(&1u16.to_le_bytes());
        body[67..69].copy_from_slice(&300u16.to_le_bytes());
        body[69..71].copy_from_slice(&3u16.to_le_bytes());
        for (minute, price) in [(570u16, 10.0f32), (571, 10.1), (572, 10.2)] {
            body.extend_from_slice(&minute.to_le_bytes());
            body.extend_from_slice(&price.to_le_bytes());
            body.extend_from_slice(&(price + 0.01).to_le_bytes());
            body.extend_from_slice(&100u16.to_le_bytes());
            body.extend_from_slice(&0xFFFFu16.to_le_bytes());
        }
        let reply = decode_tick_charts(&body).unwrap();
        assert_eq!(reply.total, 3);
        assert_eq!(reply.ticks[0].volume, 0xFFFF_0064);
        assert_eq!(reply.ticks[1].price, f64::from(10.1f32));
        assert_eq!(reply.dates[0], 20261212);
        assert_eq!(reply.previous_closes[0], 10.0);
        assert_eq!(format_session_date(reply.dates[0]), "2026-12-12");
        assert_eq!(
            tick_time(reply.dates[0], 570).unwrap().to_string(),
            "2026-12-12 09:30:00"
        );
        assert_eq!(
            tick_time(reply.dates[0], 1500).unwrap().to_string(),
            "2026-12-13 01:00:00",
            "night-session minutes wrap into the next day"
        );
    }

    fn f32_bits(value: f32) -> u32 {
        value.to_bits()
    }
}

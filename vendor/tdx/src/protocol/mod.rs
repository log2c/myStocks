//! Runtime-independent TDX protocol framing and wire models.

pub mod common;
pub mod directory;
pub mod frame;
pub mod mac;
pub mod standard;

#[cfg(feature = "zhb")]
pub mod zhb;

pub mod exhq;

pub use common::{
    code_fixed, f32_at, gbk, parse_date, parse_date_time, u16_at, u32_at, varint, EXTENDED_PREFIX,
    STANDARD_PREFIX,
};
pub use directory::{
    decode_count as decode_security_count, decode_list as decode_security_list,
    frame_count as frame_security_count, frame_list as frame_security_list, SecurityEntry,
    SecurityPage, TYPE_COUNT as TYPE_SECURITY_COUNT, TYPE_LIST as TYPE_SECURITY_LIST,
};
pub use frame::{
    decode, encode, read_from, Frame, Response, FRAME_HEADER_LENGTH, MAX_FRAME_LENGTH, PREFIX,
    RESPONSE_HEADER_LENGTH, RESPONSE_MARKER, RESPONSE_PREFIX,
};
pub use mac::{
    decode_bars as decode_mac_bars, decode_quotes as decode_mac_quotes,
    decode_tick_charts as decode_mac_tick_charts, field_bit, field_definition,
    frame_bars as frame_mac_bars, frame_board_quotes as frame_mac_board_quotes,
    frame_quotes as frame_mac_quotes, frame_tick_charts as frame_mac_tick_charts, mac_board_code,
    DynamicValue, FieldBitmap, FieldDef, FieldFormat, MacBar, MacBarsReply, MacBarsRequest,
    MacBoardQuotesRequest, MacQuote, MacQuotesReply, MacSnapshot, MacTick, MacTickChartsReply,
    MacTickChartsRequest, BITMAP_LEN, FIELD_DEFINITIONS, TYPE_BARS, TYPE_BOARD_QUOTES, TYPE_QUOTES,
    TYPE_TICK_CHARTS,
};

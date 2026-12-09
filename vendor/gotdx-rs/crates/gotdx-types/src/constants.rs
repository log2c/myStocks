//! Numeric/string constants mirroring the Go `types` package.
//!
//! Names are kept identical to the Go identifiers so the parity tooling can map
//! symbols mechanically; the module therefore allows non-upper-case globals.
#![allow(non_upper_case_globals)]

use crate::block::BlockType;
use crate::market::Market;

// Instrument kind (Go: STOCK, INDEX, BLOCK, ETF).
/// Stock.
pub const STOCK: i32 = 0;
/// Index.
pub const INDEX: i32 = 1;
/// Block/sector.
pub const BLOCK: i32 = 2;
/// ETF.
pub const ETF: i32 = 3;

// Market suffix strings.
/// Shenzhen suffix.
pub const MarketSZName: &str = "SZ";
/// Shanghai suffix.
pub const MarketSHName: &str = "SH";
/// Beijing suffix.
pub const MarketBJName: &str = "BJ";
/// Hong Kong suffix.
pub const MarketHKName: &str = "HK";
/// US suffix.
pub const MarketUSName: &str = "US";

// Extended-market instrument categories.
pub const ExMarketStock: u8 = 1;
pub const ExMarketHK: u8 = 2;
pub const ExMarketFutures: u8 = 3;
pub const ExMarketFX: u8 = 4;
pub const ExMarketIndex: u8 = 5;
pub const ExMarketValuation: u8 = 6;
pub const ExMarketMoney: u8 = 7;
pub const ExMarketFund: u8 = 8;
pub const ExMarketMonetaryFund: u8 = 9;
pub const ExMarketIndicator: u8 = 10;
pub const ExMarketMirror: u8 = 11;
pub const ExMarketOption: u8 = 12;
pub const ExMarketUS: u8 = 13;
pub const ExMarketDE: u8 = 14;
pub const ExMarketSG: u8 = 15;

// Extended-market fine-grained categories.
pub const ExCategoryTempStock: u8 = 1;
pub const ExCategoryZZFuturesOption: u8 = 4;
pub const ExCategoryDLFuturesOption: u8 = 5;
pub const ExCategorySHFuturesOption: u8 = 6;
pub const ExCategoryCFFEXOption: u8 = 7;
pub const ExCategorySHStockOption: u8 = 8;
pub const ExCategorySZStockOption: u8 = 9;
pub const ExCategoryBasicFX: u8 = 10;
pub const ExCategoryCrossFX: u8 = 11;
pub const ExCategoryIntlIndex: u8 = 12;
pub const ExCategoryCOMEXFutures: u8 = 16;
pub const ExCategoryNYMEXFutures: u8 = 17;
pub const ExCategoryCBOTFutures: u8 = 18;
pub const ExCategoryHKFinancialFutures: u8 = 23;
pub const ExCategoryHKFinancialOptions: u8 = 24;
pub const ExCategoryHKStockFutures: u8 = 25;
pub const ExCategoryHKStockOptions: u8 = 26;
pub const ExCategoryHKIndex: u8 = 27;
pub const ExCategoryZZFutures: u8 = 28;
pub const ExCategoryDLFutures: u8 = 29;
pub const ExCategorySHFutures: u8 = 30;
pub const ExCategoryHKMainBoard: u8 = 31;
pub const ExCategoryOpenEndFund: u8 = 33;
pub const ExCategoryMonetaryFund: u8 = 34;
pub const ExCategoryMacroIndicator: u8 = 38;
pub const ExCategoryFuturesIndex: u8 = 42;
pub const ExCategoryBToH: u8 = 43;
pub const ExCategoryNEEQ: u8 = 44;
pub const ExCategorySHGold: u8 = 46;
pub const ExCategoryCFFEXFutures: u8 = 47;
pub const ExCategoryHKGEM: u8 = 48;
pub const ExCategoryHKFund: u8 = 49;
pub const ExCategoryTreasuryValuation: u8 = 54;
pub const ExCategorySunshinePrivateFund: u8 = 56;
pub const ExCategoryBrokerCollective: u8 = 57;
pub const ExCategoryBrokerMonetary: u8 = 58;
pub const ExCategoryMainFuturesContract: u8 = 60;
pub const ExCategoryCSIIndex: u8 = 62;
pub const ExCategoryGZArbitrageFutures: u8 = 65;
pub const ExCategoryGZFutures: u8 = 66;
pub const ExCategoryGZOptions: u8 = 67;
pub const ExCategoryRiskControlIndex: u8 = 68;
pub const ExCategoryHuazhengIndex: u8 = 69;
pub const ExCategoryExtendedSectorIndex: u8 = 70;
pub const ExCategoryHKStock: u8 = 71;
pub const ExCategoryGEStock: u8 = 73;
pub const ExCategoryUSStock: u8 = 74;
pub const ExCategorySGStock: u8 = 78;
pub const ExCategoryMoneyMarket: u8 = 91;
pub const ExCategoryFundValuation: u8 = 93;
pub const ExCategoryHKDarkPool: u8 = 98;
pub const ExCategoryCodeMirror: u8 = 100;
pub const ExCategorySZSEIndex: u8 = 102;

// Default request sizes.
pub const DefaultSecurityListCount: u16 = 1600;
pub const DefaultTickChartCount: u16 = 0xba00;
pub const DefaultAuctionCount: u16 = 500;
pub const DefaultUnusualCount: u16 = 600;
pub const DefaultTopBoardSize: u16 = 20;
pub const DefaultQuotesListCount: u16 = 80;
pub const DefaultExListCount: u16 = 2000;
pub const DefaultExQuotesCount: u16 = 100;
pub const DefaultDownloadSize: u16 = 0x7530;

// Adjustment modes.
pub const AdjustNone: u16 = 0;
pub const AdjustQFQ: u16 = 1;
pub const AdjustHFQ: u16 = 2;

// Main-market security-list categories.
pub const CategorySH: u8 = 0;
pub const CategorySZ: u8 = 2;
pub const CategoryA: u8 = 6;
pub const CategoryB: u8 = 7;
pub const CategoryKCB: u8 = 8;
pub const CategoryBJ: u8 = 12;
pub const CategoryCYB: u8 = 14;

// Quote-list filters (bitmap).
pub const FilterNew: u16 = 1;
pub const FilterKC: u16 = 2;
pub const FilterST: u16 = 4;
pub const FilterCY: u16 = 8;
pub const FilterHKConnect: u16 = 16;
pub const FilterBJ: u16 = 32;
pub const FilterApproval: u16 = 64;
pub const FilterRegistration: u16 = 128;

// Quote-list sort fields.
pub const SortCode: u16 = 0x0;
pub const SortName: u16 = 0x1;
pub const SortPreClose: u16 = 0x2;
pub const SortOpen: u16 = 0x3;
pub const SortHigh: u16 = 0x4;
pub const SortLow: u16 = 0x5;
pub const SortPrice: u16 = 0x6;
pub const SortBid: u16 = 0x7;
pub const SortAsk: u16 = 0x8;
pub const SortVolume: u16 = 0x9;
pub const SortTotalAmount: u16 = 0x0a;
pub const SortLastVolume: u16 = 0x0b;
pub const SortChange: u16 = 0x0c;
pub const SortIndustry: u16 = 0x0d;
pub const SortChangePct: u16 = 0x0e;
pub const SortAmplitudePct: u16 = 0x0f;
pub const SortAvg: u16 = 0x10;
pub const SortPEDynamic: u16 = 0x11;
pub const SortEntrustRatio: u16 = 0x12;
pub const SortInsideVolume: u16 = 0x13;
pub const SortOutsideVolume: u16 = 0x14;
pub const SortInOutRatio: u16 = 0x15;
pub const SortBidVolume: u16 = 0x17;
pub const SortAskVolume: u16 = 0x18;
pub const SortLockedRatio: u16 = 0x1b;
pub const SortLockedAmount: u16 = 0x1c;
pub const SortOpenAmount: u16 = 0x1d;
pub const SortOpenTurnoverPct: u16 = 0x1e;
pub const SortVolRatio: u16 = 0x23;
pub const SortTurnoverRate: u16 = 0x24;
pub const SortFloatShares: u16 = 0x25;
pub const SortFloatMarketCap: u16 = 0x26;
pub const SortTotalMarketCapAB: u16 = 0x27;
pub const SortUnmatchedVolume: u16 = 0x2a;
pub const SortStrengthPct: u16 = 0x2d;
pub const SortSpeedPct: u16 = 0x2e;
pub const SortActivity: u16 = 0x2f;
pub const SortShortTurnoverPct: u16 = 0xcc;
pub const SortVolSpeedPct: u16 = 0xd0;
pub const SortChange5DPct: u16 = 0xd1;
pub const SortChange10DPct: u16 = 0xd2;
pub const SortMainNetAmount: u16 = 0xd4;
pub const SortMainNetRatio: u16 = 0xd7;
pub const SortAuctionLimitBuy: u16 = 0x102;
pub const SortAuctionLimitSell: u16 = 0x103;
pub const SortLimitUpTime: u16 = 0x108;
pub const SortLimitDownTime: u16 = 0x109;
pub const SortOpenSnatchPct: u16 = 0x10a;
pub const SortAmount2M: u16 = 0x10c;
pub const SortOpenPct: u16 = 0x119;
pub const SortHighPct: u16 = 0x11a;
pub const SortLowPct: u16 = 0x11b;
pub const SortAvgChangePct: u16 = 0x11c;
pub const SortDrawdownPct: u16 = 0x11e;
pub const SortAttackPct: u16 = 0x11f;
pub const SortYTDPct: u16 = 0x121;
pub const SortConsecutiveUpDays: u16 = 0x138;
pub const SortChange3DPct: u16 = 0x139;
pub const SortDividendYieldRate: u16 = 0x13a;
pub const SortChange20DPct: u16 = 0x172;
pub const SortChange60DPct: u16 = 0x173;
pub const SortPrevChangePct: u16 = 0x17e;
pub const SortMTDPct: u16 = 0x19c;
pub const SortChange1YPct: u16 = 0x19d;
pub const SortPETTM: u16 = 0x3ee;
pub const SortPEStatic: u16 = 0x3ef;

// Sort direction.
pub const SortOrderNone: u16 = 0;
pub const SortOrderDesc: u16 = 1;
pub const SortOrderAsc: u16 = 2;

// TDX server block data file names.
pub const BlockFileDefault: &str = "block.dat";
pub const BlockFileZS: &str = "block_zs.dat";
pub const BlockFileFG: &str = "block_fg.dat";
pub const BlockFileGN: &str = "block_gn.dat";

// Board types.
pub const BoardTypeHY: u16 = 0;
pub const BoardTypeHY2: u16 = 1;
pub const BoardTypeGN: u16 = 3;
pub const BoardTypeFG: u16 = 4;
pub const BoardTypeDQ: u16 = 5;
pub const BoardTypeUnknown: u16 = 6;
pub const BoardTypeHYOther: u16 = 7;
pub const BoardTypeOther11: u16 = 8;
pub const BoardTypeOther12: u16 = 9;
pub const BoardTypeAll: u16 = 255;

// Extended-market board types.
pub const ExBoardTypeHKAll: u16 = 0;
pub const ExBoardTypeHKGN: u16 = 1;
pub const ExBoardTypeHKHY: u16 = 2;
pub const ExBoardTypeUSAll: u16 = 3;
pub const ExBoardTypeUSGN: u16 = 4;
pub const ExBoardTypeUSHY: u16 = 5;

// K-line period codes (raw values; see also `KLineType`).
pub const KLINE_TYPE_5MIN: u16 = 0;
pub const KLINE_TYPE_15MIN: u16 = 1;
pub const KLINE_TYPE_30MIN: u16 = 2;
pub const KLINE_TYPE_1HOUR: u16 = 3;
pub const KLINE_TYPE_DAILY: u16 = 4;
pub const KLINE_TYPE_WEEKLY: u16 = 5;
pub const KLINE_TYPE_MONTHLY: u16 = 6;
pub const KLINE_TYPE_EXHQ_1MIN: u16 = 7;
pub const KLINE_TYPE_1MIN: u16 = 8;
pub const KLINE_TYPE_RI_K: u16 = 9;
pub const KLINE_TYPE_3MONTH: u16 = 10;
pub const KLINE_TYPE_YEARLY: u16 = 11;
pub const KLINE_TYPE_SECONDS: u16 = 13;

// Go-compatible module-level aliases for typed constants. These are useful for
// code that mirrors the Go API; idiomatic Rust code can use `Market::SZ` and
// `BlockType::MAIN_BOARD` instead.
pub const MarketSZ: Market = Market::SZ;
pub const MarketSH: Market = Market::SH;
pub const MarketBJ: Market = Market::BJ;
pub const MarketHK: Market = Market::HK;
pub const MarketUSA: Market = Market::USA;

pub const BlockMainBoard: BlockType = BlockType::MAIN_BOARD;
pub const BlockSTAR: BlockType = BlockType::STAR;
pub const BlockChiNext: BlockType = BlockType::CHI_NEXT;
pub const BlockBJSE: BlockType = BlockType::BJSE;
pub const BlockHK: BlockType = BlockType::HK;
pub const BlockUS: BlockType = BlockType::US;
pub const BlockOther: BlockType = BlockType::OTHER;

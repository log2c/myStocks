use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{fmt, str::FromStr};
use thiserror::Error;

/// TDX 主行情、扩展行情，或尚无可靠映射但必须保留的旧来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarketFamily {
    Main,
    Ex,
    Legacy,
}

/// 证券唯一标识。主/扩展市场使用 `tdx:main:1:600519` 等规范字符串。
///
/// 旧代码只有在映射已验证时才迁移；如东方财富板块 `90.BK0420` 保留为
/// Legacy，既不会误查另一证券，也不会在保存自选时丢失。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecurityId {
    family: MarketFamily,
    market: u16,
    symbol: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SecurityIdError {
    #[error("证券代码格式无效：{0}")]
    InvalidFormat(String),
    #[error("市场编号无效：{0}")]
    InvalidMarket(String),
    #[error("证券符号无效：{0}")]
    InvalidSymbol(String),
    #[error("旧代码没有经过验证的 TDX 映射：{0}")]
    Unsupported(String),
}

/// 单条旧代码迁移的结果，供存储层判断是否需要重写配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityMigration {
    pub security: SecurityId,
    pub changed: bool,
    pub supported: bool,
}

impl SecurityId {
    pub fn new(
        family: MarketFamily,
        market: u16,
        symbol: impl Into<String>,
    ) -> Result<Self, SecurityIdError> {
        let symbol = symbol.into().trim().to_ascii_uppercase();
        if family != MarketFamily::Legacy && market > 255 {
            return Err(SecurityIdError::InvalidMarket(market.to_string()));
        }
        let maximum = if family == MarketFamily::Legacy {
            64
        } else {
            22
        };
        if symbol.is_empty()
            || symbol.len() > maximum
            || !symbol
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        {
            return Err(SecurityIdError::InvalidSymbol(symbol));
        }
        Ok(Self {
            family,
            market,
            symbol,
        })
    }

    /// 解析规范代码及旧版 SH/SZ/BJ/HK、数字市场和主力合约写法。
    pub fn parse(raw: &str) -> Result<Self, SecurityIdError> {
        let text = raw.trim();
        let upper = text.to_ascii_uppercase();
        if upper.starts_with("TDX:") {
            let parts: Vec<_> = text.split(':').collect();
            if parts.len() != 4 {
                return Err(SecurityIdError::InvalidFormat(text.into()));
            }
            let family = match parts[1].to_ascii_lowercase().as_str() {
                "main" => MarketFamily::Main,
                "ex" => MarketFamily::Ex,
                _ => return Err(SecurityIdError::InvalidFormat(text.into())),
            };
            if parts[2].is_empty() || parts[2].len() > 3 || !digits(parts[2]) {
                return Err(SecurityIdError::InvalidMarket(parts[2].into()));
            }
            let market = parts[2]
                .parse::<u16>()
                .map_err(|_| SecurityIdError::InvalidMarket(parts[2].into()))?;
            return Self::new(family, market, parts[3]);
        }
        match upper.as_str() {
            "HSI" | "HSCEI" => return Self::new(MarketFamily::Ex, 27, upper),
            "HSTECH" => return Self::new(MarketFamily::Ex, 27, "HZ5017"),
            "XIN9" => return Self::new(MarketFamily::Legacy, 100, "XIN9"),
            _ => {}
        }
        if upper.starts_with("BK") {
            return Self::new(MarketFamily::Legacy, 90, upper);
        }
        for (prefix, market) in [("SH", 1), ("SZ", 0), ("BJ", 2)] {
            if let Some(symbol) = upper.strip_prefix(prefix) {
                if symbol.len() == 6 && digits(symbol) {
                    return Self::mainland(market, symbol);
                }
                return Err(SecurityIdError::InvalidSymbol(symbol.into()));
            }
            if let Some(symbol) = upper.strip_suffix(&format!(".{prefix}")) {
                if symbol.len() == 6 && digits(symbol) {
                    return Self::mainland(market, symbol);
                }
                return Err(SecurityIdError::InvalidSymbol(symbol.into()));
            }
        }
        if let Some(symbol) = upper
            .strip_prefix("HK")
            .or_else(|| upper.strip_suffix(".HK"))
        {
            return Self::hong_kong(symbol);
        }
        if digits(&upper) {
            return match upper.len() {
                5 => Self::hong_kong(&upper),
                6 => {
                    let market = if upper.starts_with(['5', '6', '9'])
                        || matches!(upper.as_str(), "000300" | "000680" | "000688" | "000905")
                    {
                        1
                    } else {
                        0
                    };
                    Self::mainland(market, &upper)
                }
                _ => Err(SecurityIdError::InvalidFormat(text.into())),
            };
        }
        if let Some((market, symbol)) = upper.split_once('.') {
            let market = market.trim();
            let symbol = symbol.trim();
            if !digits(market) {
                return Err(SecurityIdError::InvalidMarket(market.into()));
            }
            let market = market
                .parse::<u16>()
                .map_err(|_| SecurityIdError::InvalidMarket(market.into()))?;
            match market {
                0..=2 if symbol.len() == 6 && digits(symbol) => {
                    return Self::mainland(market, symbol);
                }
                0..=2 => return Err(SecurityIdError::InvalidSymbol(symbol.into())),
                116 => return Self::hong_kong(symbol),
                100 | 124 => match symbol {
                    "HSI" | "HSCEI" => return Self::new(MarketFamily::Ex, 27, symbol),
                    "HSTECH" => return Self::new(MarketFamily::Ex, 27, "HZ5017"),
                    _ => {}
                },
                113 | 114 | 115 | 8 if symbol.bytes().any(|c| c.is_ascii_alphabetic()) => {
                    let mapped_market = match market {
                        113 => 29,
                        114 => 30,
                        115 => 28,
                        _ => 47,
                    };
                    let contract = if let Some(root) = symbol.strip_suffix('0').filter(|root| {
                        !root.is_empty() && root.bytes().all(|c| c.is_ascii_alphabetic())
                    }) {
                        format!("{root}L8")
                    } else {
                        symbol.into()
                    };
                    return Self::new(MarketFamily::Ex, mapped_market, contract);
                }
                133 if symbol == "USDCNH" => return Self::new(MarketFamily::Ex, 10, symbol),
                _ => {}
            }
            return Self::new(MarketFamily::Legacy, market, symbol);
        }
        Err(SecurityIdError::InvalidFormat(text.into()))
    }

    fn mainland(market: u16, symbol: &str) -> Result<Self, SecurityIdError> {
        let market = if market == 0 && (symbol.starts_with("92") || symbol.starts_with(['8', '4']))
        {
            2
        } else {
            market
        };
        Self::new(MarketFamily::Main, market, symbol)
    }

    fn hong_kong(symbol: &str) -> Result<Self, SecurityIdError> {
        if !digits(symbol) || symbol.len() > 5 {
            return Err(SecurityIdError::InvalidSymbol(symbol.into()));
        }
        Self::new(MarketFamily::Ex, 31, format!("{symbol:0>5}"))
    }

    pub const fn family(&self) -> MarketFamily {
        self.family
    }
    pub const fn market(&self) -> u16 {
        self.market
    }
    pub fn symbol(&self) -> &str {
        &self.symbol
    }
    pub fn canonical(&self) -> String {
        match self.family {
            MarketFamily::Main => format!("tdx:main:{}:{}", self.market, self.symbol),
            MarketFamily::Ex => format!("tdx:ex:{}:{}", self.market, self.symbol),
            MarketFamily::Legacy => format!("{}.{}", self.market, self.symbol),
        }
    }
    pub const fn is_supported(&self) -> bool {
        !matches!(self.family, MarketFamily::Legacy)
    }
    pub const fn is_extended(&self) -> bool {
        matches!(self.family, MarketFamily::Ex)
    }
    pub fn is_hong_kong(&self) -> bool {
        (self.family == MarketFamily::Ex && matches!(self.market, 27 | 31 | 48 | 49 | 71))
            || (self.family == MarketFamily::Legacy && matches!(self.market, 116 | 128))
    }
    pub fn is_sector(&self) -> bool {
        (self.family == MarketFamily::Main && self.symbol.starts_with("88"))
            || (self.family == MarketFamily::Legacy
                && self.market == 90
                && self.symbol.starts_with("BK"))
    }
    pub fn is_predefined_index(&self) -> bool {
        match self.family {
            MarketFamily::Main => matches!(
                (self.market, self.symbol.as_str()),
                (
                    1,
                    "000001" | "000680" | "000688" | "000300" | "000905" | "000852" | "000016"
                ) | (0, "399001" | "399006" | "399300")
            ),
            MarketFamily::Ex => {
                self.market == 27 && matches!(self.symbol.as_str(), "HSI" | "HSCEI" | "HZ5017")
            }
            MarketFamily::Legacy => self.market == 100 && self.symbol == "XIN9",
        }
    }
    /// 主行情指数和板块不参加开盘集合竞价。
    pub fn has_opening_auction(&self) -> bool {
        self.family == MarketFamily::Main
            && self.market <= 2
            && !self.is_predefined_index()
            && !self.is_sector()
            && self.symbol.len() == 6
            && digits(&self.symbol)
            && !(self.market == 0 && self.symbol.starts_with("399"))
            && !(self.market == 1 && self.symbol.starts_with("000"))
    }
    pub fn is_cost_editable(&self) -> bool {
        match self.family {
            MarketFamily::Main => {
                self.market <= 2
                    && self.symbol.len() == 6
                    && digits(&self.symbol)
                    && !self.is_predefined_index()
                    && !self.is_sector()
            }
            MarketFamily::Ex => matches!(self.market, 31 | 48 | 49 | 71),
            MarketFamily::Legacy => self.market == 128 && digits(&self.symbol),
        }
    }
    pub const fn supports_timeline(&self) -> bool {
        self.is_supported()
    }
    pub fn require_supported(&self) -> Result<&Self, SecurityIdError> {
        if self.is_supported() {
            Ok(self)
        } else {
            Err(SecurityIdError::Unsupported(self.canonical()))
        }
    }
    /// 中国主板/创业板/科创板/北交所常规涨跌幅限制；指数和扩展市场不推断。
    pub fn price_limit_pct(&self) -> Option<f64> {
        if self.family != MarketFamily::Main || self.market > 2 || !self.is_cost_editable() {
            return None;
        }
        Some(
            if self.market == 2
                || self.symbol.starts_with(['8', '4'])
                || self.symbol.starts_with("92")
            {
                30.0
            } else if self.is_high_limit() {
                20.0
            } else {
                10.0
            },
        )
    }
    pub fn is_high_limit(&self) -> bool {
        self.family == MarketFamily::Main
            && ["300", "301", "688", "689"]
                .iter()
                .any(|prefix| self.symbol.starts_with(prefix))
    }
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit())
}

pub fn migrate_legacy_code(raw: &str) -> Result<SecurityMigration, SecurityIdError> {
    let security = SecurityId::parse(raw)?;
    Ok(SecurityMigration {
        changed: raw != security.canonical(),
        supported: security.is_supported(),
        security,
    })
}

pub fn normalize_watch_code(raw: &str) -> Result<String, SecurityIdError> {
    SecurityId::parse(raw).map(|id| id.canonical())
}
pub fn is_supported_code(raw: &str) -> bool {
    SecurityId::parse(raw).is_ok_and(|id| id.is_supported())
}

impl fmt::Display for SecurityId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.canonical())
    }
}
impl FromStr for SecurityId {
    type Err = SecurityIdError;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}
impl TryFrom<&str> for SecurityId {
    type Error = SecurityIdError;
    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}
impl Serialize for SecurityId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.canonical())
    }
}
impl<'de> Deserialize<'de> for SecurityId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

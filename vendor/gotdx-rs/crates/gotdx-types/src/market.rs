use std::fmt;

/// Identifies the exchange a security belongs to.
///
/// The representation is a newtype over `u8` instead of an exhaustive enum: the
/// protocol may return market codes outside the known set and callers should be
/// able to carry them without losing data. The zero value is [`Market::SZ`],
/// matching the Go `types.Market` zero value.
#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Market(pub u8);

impl Market {
    /// Shenzhen Stock Exchange, protocol code `0`.
    pub const SZ: Self = Self(0);
    /// Shanghai Stock Exchange, protocol code `1`.
    pub const SH: Self = Self(1);
    /// Beijing Stock Exchange, protocol code `2`.
    pub const BJ: Self = Self(2);
    /// Hong Kong Exchange, protocol code `3`.
    pub const HK: Self = Self(3);
    /// US markets, protocol code `4`.
    pub const USA: Self = Self(4);

    /// Returns the underlying protocol code.
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self.0
    }

    /// Go-compatible alias of [`Market::as_u8`].
    #[allow(non_snake_case)]
    #[inline]
    pub const fn Uint8(self) -> u8 {
        self.0
    }

    /// Go-compatible alias of [`Market::suffix`].
    #[allow(non_snake_case)]
    pub const fn String(self) -> &'static str {
        self.suffix()
    }

    /// Returns the two-letter uppercase suffix used when joining a code, e.g. `SZ`.
    pub const fn suffix(self) -> &'static str {
        match self.0 {
            0 => "SZ",
            1 => "SH",
            2 => "BJ",
            3 => "HK",
            4 => "US",
            _ => "unknown",
        }
    }

    /// Returns the Chinese display name, matching Go `Market.Name`.
    pub const fn name(self) -> &'static str {
        match self.0 {
            0 => "深圳",
            1 => "上海",
            2 => "北京",
            3 => "香港",
            4 => "美国",
            _ => "未知",
        }
    }
}

impl From<u8> for Market {
    #[inline]
    fn from(value: u8) -> Self {
        Self(value)
    }
}

impl From<Market> for u8 {
    #[inline]
    fn from(value: Market) -> Self {
        value.0
    }
}

impl fmt::Display for Market {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.suffix())
    }
}

impl fmt::Debug for Market {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Market({}, {:?})", self.0, self.suffix())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_markets() {
        assert_eq!(Market::SZ.as_u8(), 0);
        assert_eq!(Market::SH.as_u8(), 1);
        assert_eq!(Market::BJ.as_u8(), 2);
        assert_eq!(Market::HK.as_u8(), 3);
        assert_eq!(Market::USA.as_u8(), 4);
        assert_eq!(Market::SH.to_string(), "SH");
        assert_eq!(Market::SH.name(), "上海");
    }

    #[test]
    fn unknown_market_is_preserved() {
        let unknown = Market::from(99);
        assert_eq!(unknown.as_u8(), 99);
        assert_eq!(unknown.suffix(), "unknown");
        assert_eq!(unknown.name(), "未知");
    }

    #[test]
    fn default_is_sz() {
        assert_eq!(Market::default(), Market::SZ);
    }
}

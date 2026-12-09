use crate::constants::*;

/// K-line period category, mirroring Go's `KLINE_TYPE_*` constants.
///
/// A transparent newtype keeps unknown server values usable.
#[repr(transparent)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct KLineType(pub u16);

impl KLineType {
    pub const FIVE_MIN: Self = Self(KLINE_TYPE_5MIN);
    pub const FIFTEEN_MIN: Self = Self(KLINE_TYPE_15MIN);
    pub const THIRTY_MIN: Self = Self(KLINE_TYPE_30MIN);
    pub const ONE_HOUR: Self = Self(KLINE_TYPE_1HOUR);
    pub const DAILY: Self = Self(KLINE_TYPE_DAILY);
    pub const WEEKLY: Self = Self(KLINE_TYPE_WEEKLY);
    pub const MONTHLY: Self = Self(KLINE_TYPE_MONTHLY);
    pub const EXHQ_1MIN: Self = Self(KLINE_TYPE_EXHQ_1MIN);
    pub const ONE_MIN: Self = Self(KLINE_TYPE_1MIN);
    pub const RI_K: Self = Self(KLINE_TYPE_RI_K);
    pub const THREE_MONTH: Self = Self(KLINE_TYPE_3MONTH);
    pub const YEARLY: Self = Self(KLINE_TYPE_YEARLY);
    pub const SECONDS: Self = Self(KLINE_TYPE_SECONDS);

    #[inline]
    pub const fn as_u16(self) -> u16 {
        self.0
    }

    /// True for minute-based categories whose timestamp packs date + total minutes.
    #[inline]
    pub const fn is_minute(self) -> bool {
        self.0 < 4 || self.0 == 7 || self.0 == 8
    }

    /// True for the second-based category.
    #[inline]
    pub const fn is_second(self) -> bool {
        self.0 == 13
    }
}

impl From<u16> for KLineType {
    #[inline]
    fn from(value: u16) -> Self {
        Self(value)
    }
}

impl From<KLineType> for u16 {
    #[inline]
    fn from(value: KLineType) -> Self {
        value.0
    }
}

/// K-line adjustment mode.
#[repr(transparent)]
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Adjust(pub u16);

impl Adjust {
    pub const NONE: Self = Self(AdjustNone);
    pub const QFQ: Self = Self(AdjustQFQ);
    pub const HFQ: Self = Self(AdjustHFQ);

    #[inline]
    pub const fn as_u16(self) -> u16 {
        self.0
    }
}

impl From<u16> for Adjust {
    #[inline]
    fn from(value: u16) -> Self {
        Self(value)
    }
}

impl From<Adjust> for u16 {
    #[inline]
    fn from(value: Adjust) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories() {
        assert!(KLineType::FIVE_MIN.is_minute());
        assert!(KLineType::EXHQ_1MIN.is_minute());
        assert!(KLineType::ONE_MIN.is_minute());
        assert!(!KLineType::DAILY.is_minute());
        assert!(KLineType::SECONDS.is_second());
        assert_eq!(KLineType::DAILY.as_u16(), 4);
        assert_eq!(Adjust::HFQ.as_u16(), 2);
    }
}

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{Local, TimeZone};
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Time-series item with a millisecond score.
pub trait TimeSeriesItem: Serialize + DeserializeOwned + Clone {
    fn ts_score(&self) -> i64;
}

pub fn ts_key(prefix: &str, name: &str) -> String {
    format!("{prefix}:ts:{name}")
}

/// Encoded live-slot payload: `score|updated_ms|base64(msgpack)`.
pub fn live_value<T: Serialize>(score_ms: i64, value: &T) -> Option<String> {
    let encoded = rmp_serde::to_vec(value).ok()?;
    Some(format!(
        "{score_ms}|{}|{}",
        Local::now().timestamp_millis(),
        B64.encode(encoded)
    ))
}

/// Decoded window result.
#[derive(Debug, Clone, Default)]
pub struct TsRange<T> {
    pub items: Vec<T>,
}

impl<T> TsRange<T> {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

pub fn score_of(naive: chrono::NaiveDateTime) -> i64 {
    Local
        .from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

pub fn decode_item<T: DeserializeOwned>(payload: &str) -> Option<T> {
    let bytes = B64.decode(payload).ok()?;
    rmp_serde::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_value_roundtrip() {
        let value = vec![1u16, 2, 3];
        let encoded = live_value(123, &value).unwrap();
        assert!(encoded.starts_with("123|"));
        let payload = encoded.rsplit('|').next().unwrap();
        assert_eq!(decode_item::<Vec<u16>>(payload).unwrap(), value);
        assert_eq!(ts_key("p", "n"), "p:ts:n");
    }
}

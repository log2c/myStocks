//! 行情年龄只使用接口时间，网络请求和缓存命中不会重置它。
pub(crate) fn quote_age_text(now_ms: i64, updated_at_ms: Option<i64>) -> Option<String> {
    let updated_at_ms = updated_at_ms.filter(|timestamp| *timestamp > 0)?;
    let elapsed = now_ms.checked_sub(updated_at_ms)?;
    if elapsed < 0 {
        return None;
    }
    let seconds = elapsed / 1000;
    let text = if seconds < 60 {
        format!("{seconds}s前")
    } else if seconds < 3600 {
        format!("{}m前", seconds / 60)
    } else if seconds < 86400 {
        format!("{}h前", seconds / 3600)
    } else {
        format!("{}d前", seconds / 86400)
    };
    Some(text)
}

pub(crate) fn now_ms() -> Option<i64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
}

#[cfg(test)]
mod tests {
    use super::quote_age_text;

    #[test]
    fn api_timestamp_keeps_aging_without_new_requests() {
        let updated = 1_800_000_000_000;
        for (elapsed, label) in [
            (0, "0s前"),
            (1000, "1s前"),
            (59000, "59s前"),
            (60000, "1m前"),
            (3600000, "1h前"),
            (86400000, "1d前"),
            (3 * 86400000, "3d前"),
        ] {
            assert_eq!(
                quote_age_text(updated + elapsed, Some(updated)).as_deref(),
                Some(label)
            );
        }
    }

    #[test]
    fn missing_invalid_future_and_overflowing_timestamps_are_hidden() {
        let now = 1_800_000_000_000;
        for timestamp in [None, Some(0), Some(-1), Some(now + 1), Some(i64::MAX)] {
            assert_eq!(quote_age_text(now, timestamp), None);
        }
        assert_eq!(quote_age_text(i64::MIN, Some(1)), None);
    }
}

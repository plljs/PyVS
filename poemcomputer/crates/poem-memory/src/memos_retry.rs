//! Native MemOS retry delay policy for managed OpenAI wire attempts.
use poem_config::memos_rate_limit::QpsLimitRule;
use std::{collections::BTreeMap, time::Duration};
pub fn delay(
    rule: &QpsLimitRule,
    attempt: u32,
    status: Option<u16>,
    connection_error: bool,
    headers: &BTreeMap<String, String>,
    now: chrono::DateTime<chrono::Utc>,
    random: f64,
) -> Result<Option<Duration>, String> {
    rule.validate()?;
    if !random.is_finite() || !(0.0..=1.0).contains(&random) {
        return Err("invalid retry randomness".into());
    }
    if let Some(status) = status {
        if !matches!(status, 408 | 409 | 429) && status < 500 {
            return Ok(None);
        }
    } else if !connection_error {
        return Ok(None);
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    };
    let requested = if status.is_some() {
        if let Some(value) = header("retry-after-ms") {
            value.parse::<f64>().ok().map(|value| value / 1000.0)
        } else if let Some(value) = header("retry-after") {
            value.parse::<f64>().ok().or_else(|| {
                chrono::DateTime::parse_from_rfc2822(value)
                    .ok()
                    .map(|date| {
                        (date.with_timezone(&chrono::Utc) - now).num_milliseconds() as f64 / 1000.0
                    })
            })
        } else {
            None
        }
    } else {
        None
    };
    if let Some(delay) = requested.filter(|value| value.is_finite() && *value >= 0.0) {
        return Ok(if delay <= rule.retry_max_delay {
            Some(Duration::from_secs_f64(delay))
        } else {
            None
        });
    }
    let cap = (rule.retry_initial_delay * 2f64.powf(f64::from(attempt))).min(rule.retry_max_delay);
    Ok(Some(Duration::from_secs_f64(
        cap / 2.0 + random * cap / 2.0,
    )))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_status_and_exponential_jitter_match_source() {
        let rule = QpsLimitRule::default();
        let now = chrono::Utc::now();
        let headers = BTreeMap::new();
        for status in [400, 401, 403, 404] {
            assert_eq!(
                delay(&rule, 0, Some(status), false, &headers, now, 0.5).unwrap(),
                None
            );
        }
        for status in [408, 409, 429, 500, 503] {
            assert_eq!(
                delay(&rule, 0, Some(status), false, &headers, now, 0.0).unwrap(),
                Some(Duration::from_millis(500))
            );
        }
        assert_eq!(
            delay(&rule, 2, None, true, &headers, now, 1.0).unwrap(),
            Some(Duration::from_secs(4))
        );
        assert_eq!(
            delay(&rule, 1000, None, true, &headers, now, 1.0).unwrap(),
            Some(Duration::from_secs(8))
        );
        assert_eq!(
            delay(&rule, 0, None, false, &headers, now, 0.0).unwrap(),
            None
        );
    }
    #[test]
    fn retry_headers_dates_and_bounds() {
        let rule = QpsLimitRule::default();
        let now = chrono::DateTime::from_timestamp(0, 0).unwrap();
        let check = |headers: BTreeMap<String, String>| {
            delay(&rule, 0, Some(429), false, &headers, now, 0.0).unwrap()
        };
        assert_eq!(
            check(BTreeMap::from([("Retry-After-Ms".into(), "1200".into())])),
            Some(Duration::from_millis(1200))
        );
        assert_eq!(
            check(BTreeMap::from([(
                "retry-after".into(),
                "Thu, 01 Jan 1970 00:00:03 GMT".into()
            )])),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            check(BTreeMap::from([("retry-after".into(), "9".into())])),
            None
        );
        assert_eq!(
            check(BTreeMap::from([("retry-after".into(), "NaN".into())])),
            Some(Duration::from_millis(500))
        );
        assert!(delay(&rule, 0, None, true, &BTreeMap::new(), now, f64::NAN).is_err());
    }
}

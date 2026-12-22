use crate::store::{
    effective_refresh_secs, KeyCache, QuotaSnapshot, QuotaSource, DEFAULT_QUOTA_PER_UNIT,
    DEFAULT_USD_EXCHANGE_RATE,
};
use chrono::Utc;
use reqwest::blocking::Client;
use reqwest::header::RETRY_AFTER;
use reqwest::StatusCode;
use serde::Deserialize;
use std::time::Duration;

const STATUS_CACHE_TTL_SECS: i64 = 24 * 60 * 60;
const DEFAULT_RETRY_AFTER_SECS: i64 = 600;

#[derive(Debug)]
pub enum FetchOutcome {
    Updated,
    RateLimited(String),
    Error(String),
}

#[derive(Debug, Deserialize)]
struct StatusResponse {
    data: Option<StatusData>,
}

#[derive(Debug, Deserialize)]
struct StatusData {
    quota_per_unit: Option<f64>,
    usd_exchange_rate: Option<f64>,
    quota_display_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenUsageResponse {
    code: Option<bool>,
    data: Option<TokenUsageData>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenUsageData {
    name: Option<String>,
    total_granted: Option<f64>,
    total_used: Option<f64>,
    total_available: Option<f64>,
    unlimited_quota: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct TokenLogResponse {
    success: Option<bool>,
    data: Option<Vec<TokenLogItem>>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenLogItem {
    id: Option<u64>,
    user_id: Option<u64>,
    created_at: Option<i64>,
    username: Option<String>,
    token_name: Option<String>,
    other: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenLogOther {
    subscription_plan_title: Option<String>,
    subscription_id: Option<u64>,
    subscription_total: Option<f64>,
    subscription_used: Option<f64>,
    subscription_remain: Option<f64>,
}

pub fn build_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("token-quota-bar/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

pub fn fetch_quota(
    base_url: &str,
    api_key: &str,
    refresh_interval_secs: u64,
    cache: &mut KeyCache,
    is_manual: bool,
) -> FetchOutcome {
    let now = Utc::now().timestamp();

    // 硬限制：服务端返回 429 期间，自动和手动都不再重复打接口
    if now < cache.rate_limited_until {
        let wait_secs = cache.rate_limited_until - now;
        return FetchOutcome::RateLimited(format!(
            "限流保护中，{} 后可重试",
            format_duration(wait_secs)
        ));
    }

    // 软冷却：仅限制自动轮询；用户手动点“立即刷新”直接发起请求
    if !is_manual && now < cache.next_auto_refresh_at {
        let wait_secs = cache.next_auto_refresh_at - now;
        return FetchOutcome::RateLimited(format!(
            "距下次自动刷新还有 {}",
            format_duration(wait_secs)
        ));
    }

    let client = match build_client() {
        Ok(c) => c,
        Err(e) => return FetchOutcome::Error(e),
    };

    let base = base_url.trim_end_matches('/');
    refresh_status_if_needed(&client, base, cache, now);

    let usage_url = format!("{base}/api/usage/token/");
    let usage_resp = match client.get(&usage_url).bearer_auth(api_key).send() {
        Ok(r) => r,
        Err(e) => return FetchOutcome::Error(format!("请求用量接口失败: {e}")),
    };

    if usage_resp.status() == StatusCode::UNAUTHORIZED {
        cache.next_auto_refresh_at = now + 60;
        return FetchOutcome::Error("API Key 无效或已失效 (HTTP 401)".to_string());
    }

    if usage_resp.status() == StatusCode::TOO_MANY_REQUESTS {
        let retry_secs = parse_retry_after(usage_resp.headers().get(RETRY_AFTER));
        let retry_at = now + retry_secs;
        cache.rate_limited_until = retry_at;
        cache.next_auto_refresh_at = retry_at;
        return FetchOutcome::RateLimited(format!(
            "触发限流 (429)，{} 后恢复",
            format_duration(retry_secs)
        ));
    }

    if !usage_resp.status().is_success() {
        return FetchOutcome::Error(format!("用量接口返回异常: HTTP {}", usage_resp.status()));
    }

    let usage_body = match usage_resp.text() {
        Ok(t) => t,
        Err(e) => return FetchOutcome::Error(format!("读取用量响应失败: {e}")),
    };

    let usage = match parse_usage_response(&usage_body) {
        Ok(u) => u,
        Err(e) => return FetchOutcome::Error(e),
    };

    let qpu = if cache.quota_per_unit > 0.0 {
        cache.quota_per_unit
    } else {
        DEFAULT_QUOTA_PER_UNIT
    };
    let multiplier = currency_multiplier(&cache.currency_symbol, cache.usd_exchange_rate);
    let to_display = |points: f64| points / qpu * multiplier;

    if !usage.unlimited_quota.unwrap_or(false) {
        cache.rate_limited_until = 0;
        cache.next_auto_refresh_at = now + effective_refresh_secs(refresh_interval_secs, false);
        let snapshot = QuotaSnapshot {
            plan_title: None,
            subscription_id: None,
            username: None,
            user_id: None,
            token_name: usage.name,
            unlimited_quota: false,
            total_cny: usage.total_granted.map(to_display),
            used_cny: to_display(usage.total_used.unwrap_or(0.0)),
            remain_cny: usage.total_available.map(to_display),
            last_used_at: None,
            fetched_at: now,
            source: QuotaSource::TokenUsage,
        };
        cache.snapshot = Some(snapshot);
        return FetchOutcome::Updated;
    }

    // 无限额度 Key：优先从 /api/log/token 最新日志中提取订阅套餐额度快照
    let log_url = format!("{base}/api/log/token");
    let log_resp = match client.get(&log_url).bearer_auth(api_key).send() {
        Ok(r) => r,
        Err(e) => return FetchOutcome::Error(format!("请求日志接口失败: {e}")),
    };

    if log_resp.status() == StatusCode::TOO_MANY_REQUESTS {
        let retry_secs = parse_retry_after(log_resp.headers().get(RETRY_AFTER));
        let retry_at = now + retry_secs;
        cache.rate_limited_until = retry_at;
        cache.next_auto_refresh_at = retry_at;
        return FetchOutcome::RateLimited(format!(
            "日志接口限流 (429)，{} 后恢复",
            format_duration(retry_secs)
        ));
    }

    if log_resp.status() == StatusCode::UNAUTHORIZED {
        cache.next_auto_refresh_at = now + 60;
        return FetchOutcome::Error("API Key 无效或已失效 (HTTP 401)".to_string());
    }

    if !log_resp.status().is_success() {
        return FetchOutcome::Error(format!("日志接口返回异常: HTTP {}", log_resp.status()));
    }

    let log_body = match log_resp.text() {
        Ok(t) => t,
        Err(e) => return FetchOutcome::Error(format!("读取日志响应失败: {e}")),
    };

    cache.rate_limited_until = 0;
    cache.next_auto_refresh_at = now + effective_refresh_secs(refresh_interval_secs, true);

    match parse_latest_subscription_from_logs(&log_body, qpu, multiplier, now, usage.name.clone()) {
        Ok(Some(snapshot)) => {
            cache.snapshot = Some(snapshot);
            FetchOutcome::Updated
        }
        Ok(None) => {
            let snapshot = QuotaSnapshot {
                plan_title: None,
                subscription_id: None,
                username: None,
                user_id: None,
                token_name: usage.name,
                unlimited_quota: true,
                total_cny: None,
                used_cny: to_display(usage.total_used.unwrap_or(0.0)),
                remain_cny: None,
                last_used_at: None,
                fetched_at: now,
                source: QuotaSource::TokenUsage,
            };
            cache.snapshot = Some(snapshot);
            FetchOutcome::Updated
        }
        Err(e) => FetchOutcome::Error(e),
    }
}

pub fn currency_multiplier(currency_symbol: &str, usd_exchange_rate: f64) -> f64 {
    if currency_symbol == "$" {
        1.0
    } else if usd_exchange_rate > 0.0 {
        usd_exchange_rate
    } else {
        DEFAULT_USD_EXCHANGE_RATE
    }
}

fn refresh_status_if_needed(client: &Client, base: &str, cache: &mut KeyCache, now: i64) {
    if cache.status_fetched_at > 0 && (now - cache.status_fetched_at) < STATUS_CACHE_TTL_SECS {
        return;
    }
    let url = format!("{base}/api/status");
    let Ok(resp) = client.get(&url).send() else {
        return;
    };
    if !resp.status().is_success() {
        return;
    }
    let Ok(parsed) = resp.json::<StatusResponse>() else {
        return;
    };
    if let Some(data) = parsed.data {
        if let Some(qpu) = data.quota_per_unit.filter(|v| *v > 0.0) {
            cache.quota_per_unit = qpu;
        }
        if let Some(rate) = data.usd_exchange_rate.filter(|v| *v > 0.0) {
            cache.usd_exchange_rate = rate;
        }
        if let Some(display) = data.quota_display_type {
            cache.currency_symbol = if display.eq_ignore_ascii_case("USD") {
                "$".to_string()
            } else {
                "¥".to_string()
            };
        }
        cache.status_fetched_at = now;
    }
}

fn parse_usage_response(body: &str) -> Result<TokenUsageData, String> {
    let parsed: TokenUsageResponse =
        serde_json::from_str(body).map_err(|e| format!("解析用量 JSON 失败: {e}"))?;
    if parsed.code == Some(false) {
        return Err(parsed
            .message
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "用量接口返回失败".to_string()));
    }
    parsed
        .data
        .ok_or_else(|| parsed.message.unwrap_or_else(|| "用量响应缺少 data 字段".to_string()))
}

fn parse_latest_subscription_from_logs(
    body: &str,
    quota_per_unit: f64,
    currency_multiplier: f64,
    fetched_at: i64,
    fallback_token_name: Option<String>,
) -> Result<Option<QuotaSnapshot>, String> {
    let parsed: TokenLogResponse =
        serde_json::from_str(body).map_err(|e| format!("解析日志 JSON 失败: {e}"))?;
    if parsed.success == Some(false) {
        return Err(parsed
            .message
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "日志接口返回失败".to_string()));
    }
    let Some(items) = parsed.data else {
        return Err(parsed.message.unwrap_or_else(|| "日志响应缺少 data 字段".to_string()));
    };

    let mut best: Option<((i64, u64), QuotaSnapshot)> = None;
    let to_display = |points: f64| points / quota_per_unit * currency_multiplier;

    for item in items {
        let Some(other_str) = item.other.as_deref() else {
            continue;
        };
        let Ok(other) = serde_json::from_str::<TokenLogOther>(other_str) else {
            continue;
        };
        let Some(remain) = other.subscription_remain else {
            continue;
        };

        let key = (item.created_at.unwrap_or(0), item.id.unwrap_or(0));
        let is_newer = best.as_ref().map(|(prev, _)| key > *prev).unwrap_or(true);
        if is_newer {
            let total = other.subscription_total;
            let used = other
                .subscription_used
                .or_else(|| total.map(|t| (t - remain).max(0.0)))
                .unwrap_or(0.0);

            best = Some((
                key,
                QuotaSnapshot {
                    plan_title: other.subscription_plan_title,
                    subscription_id: other.subscription_id,
                    username: item.username,
                    user_id: item.user_id,
                    token_name: item.token_name.or_else(|| fallback_token_name.clone()),
                    unlimited_quota: true,
                    total_cny: total.map(to_display),
                    used_cny: to_display(used),
                    remain_cny: Some(to_display(remain)),
                    last_used_at: item.created_at,
                    fetched_at,
                    source: QuotaSource::TokenLog,
                },
            ));
        }
    }

    Ok(best.map(|(_, s)| s))
}

pub fn parse_retry_after(header: Option<&reqwest::header::HeaderValue>) -> i64 {
    header
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|s| *s > 0)
        .unwrap_or(DEFAULT_RETRY_AFTER_SECS)
}

pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs} 秒")
    } else if secs < 3600 {
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{mins} 分钟")
        } else {
            format!("{mins} 分 {rem} 秒")
        }
    } else {
        format!("{} 小时 {} 分钟", secs / 3600, (secs % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn parses_fixed_quota_usage() {
        let json = r#"{
            "code": true,
            "data": {
                "name": "fixed",
                "total_granted": 5000000,
                "total_used": 1250000,
                "total_available": 3750000,
                "unlimited_quota": false
            },
            "message": "ok"
        }"#;
        let u = parse_usage_response(json).expect("usage should parse");
        assert_eq!(u.name.as_deref(), Some("fixed"));
        assert_eq!(u.unlimited_quota, Some(false));
        assert_eq!(u.total_available, Some(3_750_000.0));
    }

    #[test]
    fn rejects_usage_error_payload() {
        let json = r#"{"code": false, "data": {}, "message": "invalid token"}"#;
        let err = parse_usage_response(json).unwrap_err();
        assert_eq!(err, "invalid token");
    }

    #[test]
    fn picks_latest_subscription_snapshot_from_unsorted_logs() {
        let json = r#"{
            "success": true,
            "data": [
                {
                    "id": 2,
                    "user_id": 100,
                    "created_at": 1796808398,
                    "username": "alice",
                    "token_name": "my-key",
                    "other": "{\"subscription_plan_title\":\"Pro Plan\",\"subscription_id\":1001,\"subscription_total\":16500000,\"subscription_used\":9761737,\"subscription_remain\":6738263}"
                },
                {
                    "id": 1,
                    "user_id": 100,
                    "created_at": 1797837840,
                    "username": "alice",
                    "token_name": "my-key",
                    "other": "{\"subscription_plan_title\":\"Pro Plan\",\"subscription_id\":1001,\"subscription_total\":16500000,\"subscription_used\":9763178,\"subscription_remain\":6736822}"
                }
            ]
        }"#;

        let snap = parse_latest_subscription_from_logs(json, 500_000.0, 7.0, 1797900000, None)
            .expect("should parse")
            .expect("should find subscription snapshot");

        assert_eq!(snap.plan_title.as_deref(), Some("Pro Plan"));
        assert_eq!(snap.subscription_id, Some(1001));
        assert_eq!(snap.user_id, Some(100));
        assert!((snap.total_cny.unwrap() - 231.0).abs() < 0.01);
        assert!((snap.used_cny - 136.68).abs() < 0.01);
        assert!((snap.remain_cny.unwrap() - 94.32).abs() < 0.01);
    }

    #[test]
    fn handles_usd_and_cny_currency_multiplier() {
        assert_eq!(currency_multiplier("$", 7.0), 1.0);
        assert_eq!(currency_multiplier("¥", 7.0), 7.0);
        assert_eq!(currency_multiplier("¥", 0.0), DEFAULT_USD_EXCHANGE_RATE);
    }

    #[test]
    fn parses_retry_after_header() {
        let val = HeaderValue::from_static("680");
        assert_eq!(parse_retry_after(Some(&val)), 680);
        let bad = HeaderValue::from_static("invalid");
        assert_eq!(parse_retry_after(Some(&bad)), DEFAULT_RETRY_AFTER_SECS);
        assert_eq!(parse_retry_after(None), DEFAULT_RETRY_AFTER_SECS);
    }
}

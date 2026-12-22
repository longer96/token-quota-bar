use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;

pub const DEFAULT_BASE_URL: &str = "";
pub const DEFAULT_QUOTA_PER_UNIT: f64 = 500_000.0;
pub const DEFAULT_USD_EXCHANGE_RATE: f64 = 7.0;
pub const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 300;
pub const MIN_FIXED_REFRESH_SECS: i64 = 15;
pub const MIN_UNLIMITED_REFRESH_SECS: i64 = 60;
pub const MAX_REFRESH_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_refresh_interval")]
    pub refresh_interval_secs: u64,
}

fn default_base_url() -> String {
    DEFAULT_BASE_URL.to_string()
}

fn default_refresh_interval() -> u64 {
    DEFAULT_REFRESH_INTERVAL_SECS
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            base_url: default_base_url(),
            api_key: None,
            refresh_interval_secs: default_refresh_interval(),
        }
    }
}

impl AppConfig {
    pub fn effective_refresh_secs(&self, unlimited_quota: bool) -> i64 {
        let configured = i64::try_from(self.refresh_interval_secs).unwrap_or(MAX_REFRESH_SECS);
        let min_secs = if unlimited_quota {
            MIN_UNLIMITED_REFRESH_SECS
        } else {
            MIN_FIXED_REFRESH_SECS
        };
        configured.clamp(min_secs, MAX_REFRESH_SECS)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaSource {
    TokenUsage,
    TokenLog,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    pub plan_title: Option<String>,
    pub subscription_id: Option<u64>,
    pub username: Option<String>,
    pub user_id: Option<u64>,
    pub token_name: Option<String>,
    pub unlimited_quota: bool,
    pub total_cny: Option<f64>,
    pub used_cny: f64,
    pub remain_cny: Option<f64>,
    pub last_used_at: Option<i64>,
    pub fetched_at: i64,
    pub source: QuotaSource,
}

impl QuotaSnapshot {
    pub fn used_percent(&self) -> Option<f64> {
        let total = self.total_cny?;
        if total <= 0.0 {
            return None;
        }
        Some((self.used_cny / total * 100.0).clamp(0.0, 999.9))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppCache {
    #[serde(default)]
    pub snapshot: Option<QuotaSnapshot>,
    /// 自动刷新计划时间（软冷却，点击“立即刷新”可跳过）
    #[serde(default, alias = "next_allowed_fetch_at")]
    pub next_auto_refresh_at: i64,
    /// 服务端 HTTP 429 限流截止时间（硬限制，不可跳过）
    #[serde(default)]
    pub rate_limited_until: i64,
    #[serde(default = "default_quota_per_unit")]
    pub quota_per_unit: f64,
    #[serde(default = "default_usd_exchange_rate")]
    pub usd_exchange_rate: f64,
    #[serde(default = "default_currency_symbol")]
    pub currency_symbol: String,
    #[serde(default)]
    pub status_fetched_at: i64,
}

fn default_quota_per_unit() -> f64 {
    DEFAULT_QUOTA_PER_UNIT
}

fn default_usd_exchange_rate() -> f64 {
    DEFAULT_USD_EXCHANGE_RATE
}

fn default_currency_symbol() -> String {
    "¥".to_string()
}

impl Default for AppCache {
    fn default() -> Self {
        Self {
            snapshot: None,
            next_auto_refresh_at: 0,
            rate_limited_until: 0,
            quota_per_unit: DEFAULT_QUOTA_PER_UNIT,
            usd_exchange_rate: DEFAULT_USD_EXCHANGE_RATE,
            currency_symbol: default_currency_symbol(),
            status_fetched_at: 0,
        }
    }
}

pub fn app_data_dir() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("io", "longer96", "token-quota-bar") {
        dirs.config_dir().to_path_buf()
    } else {
        PathBuf::from(".token-quota-bar")
    }
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn cache_path() -> PathBuf {
    app_data_dir().join("cache.json")
}

pub fn lock_path() -> PathBuf {
    app_data_dir().join("app.lock")
}

/// 获取托盘应用单实例锁，防止双击启动多个重复状态栏图标。
pub fn acquire_single_instance_lock() -> Result<Option<File>, String> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path())
        .map_err(|e| format!("打开单实例锁文件失败: {e}"))?;

    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(format!("加锁失败: {e}")),
    }
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return AppConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let body = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配置失败: {e}"))?;
    write_file_atomic(&config_path(), &body)
}

pub fn load_cache() -> AppCache {
    let path = cache_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return AppCache::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_cache(cache: &AppCache) -> Result<(), String> {
    let body = serde_json::to_string_pretty(cache).map_err(|e| format!("序列化缓存失败: {e}"))?;
    write_file_atomic(&cache_path(), &body)
}

fn write_file_atomic(path: &PathBuf, content: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| "无法获取配置父目录".to_string())?;
    fs::create_dir_all(dir).map_err(|e| format!("创建目录失败: {e}"))?;

    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("data"),
        std::process::id()
    );
    let tmp_path = dir.join(tmp_name);

    fs::write(&tmp_path, content).map_err(|e| format!("写入临时文件失败: {e}"))?;
    restrict_permissions(&tmp_path);
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("保存文件失败: {e}")
    })?;
    Ok(())
}

pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("服务地址必须以 http:// 或 https:// 开头".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("服务地址不能包含空白或控制字符".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn sanitize_api_key(raw: &str) -> Result<String, String> {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")) {
        s = rest.trim();
    }
    s = s.trim_matches('"').trim_matches('\'').trim();
    if s.is_empty() {
        return Err("API Key 不能为空".to_string());
    }
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) || !s.is_ascii() {
        return Err("API Key 包含非法字符，请检查粘贴内容".to_string());
    }
    Ok(s.to_string())
}

#[cfg(unix)]
fn restrict_permissions(path: &PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(0o600);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &PathBuf) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_base_url() {
        assert_eq!(
            normalize_base_url("  https://api.example.com///  ").unwrap(),
            "https://api.example.com"
        );
        assert!(normalize_base_url("api.example.com").is_err());
        assert!(normalize_base_url("https://api.example.com/a b").is_err());
    }

    #[test]
    fn sanitizes_api_key() {
        assert_eq!(
            sanitize_api_key("  Bearer sk-abc123 \n").unwrap(),
            "sk-abc123"
        );
        assert_eq!(sanitize_api_key("\"sk-abc123\"").unwrap(), "sk-abc123");
        assert!(sanitize_api_key("   ").is_err());
        assert!(sanitize_api_key("sk-abc 123").is_err());
        assert!(sanitize_api_key("sk-中文").is_err());
    }

    #[test]
    fn clamps_effective_refresh_interval() {
        let mut cfg = AppConfig {
            refresh_interval_secs: 5,
            ..Default::default()
        };
        assert_eq!(cfg.effective_refresh_secs(false), MIN_FIXED_REFRESH_SECS);
        assert_eq!(cfg.effective_refresh_secs(true), MIN_UNLIMITED_REFRESH_SECS);
        cfg.refresh_interval_secs = 180;
        assert_eq!(cfg.effective_refresh_secs(true), 180);
    }
}

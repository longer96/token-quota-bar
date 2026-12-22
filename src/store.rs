use chrono::Utc;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub const DEFAULT_BASE_URL: &str = "https://token.xjjj.co";
pub const DEFAULT_QUOTA_PER_UNIT: f64 = 500_000.0;
pub const DEFAULT_USD_EXCHANGE_RATE: f64 = 7.0;
pub const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 300;
pub const MIN_FIXED_REFRESH_SECS: i64 = 15;
pub const MIN_UNLIMITED_REFRESH_SECS: i64 = 60;
pub const MAX_REFRESH_SECS: i64 = 24 * 60 * 60;
const LEGACY_KEY_ID: &str = "key-1";

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl KeyEntry {
    pub fn display_name(&self, snap: Option<&QuotaSnapshot>) -> String {
        if let Some(label) = self.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return label.to_string();
        }
        if let Some(tok) = snap
            .and_then(|s| s.token_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return tok.to_string();
        }
        mask_api_key(&self.api_key)
    }

    pub fn effective_base_url<'a>(&'a self, global_base_url: &'a str) -> &'a str {
        if let Some(url) = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return url;
        }
        let global = global_base_url.trim();
        if !global.is_empty() {
            global
        } else {
            DEFAULT_BASE_URL
        }
    }
}

pub fn mask_api_key(api_key: &str) -> String {
    let chars: Vec<char> = api_key.chars().collect();
    if chars.len() <= 10 {
        return api_key.to_string();
    }
    let prefix: String = chars[..6].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{suffix}")
}

pub fn generate_key_id(existing: &[KeyEntry]) -> String {
    loop {
        let ts = Utc::now().timestamp_millis();
        let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = format!("k-{ts}-{seq}");
        if !existing.iter().any(|k| k.id == candidate) {
            return candidate;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub keys: Vec<KeyEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_key_id: Option<String>,
    /// 兼容 v0.1.0 单 Key 配置，读取后自动迁移到 `keys`，保存时不再写入。
    #[serde(default, skip_serializing)]
    api_key: Option<String>,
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
            keys: Vec::new(),
            active_key_id: None,
            api_key: None,
            refresh_interval_secs: default_refresh_interval(),
        }
    }
}

impl AppConfig {
    /// 规范化默认地址，并把旧版单 Key 配置无损迁移到多 Key 列表。
    pub fn migrate_and_normalize(&mut self) -> bool {
        let mut changed = false;

        if self.base_url.trim().is_empty() {
            self.base_url = DEFAULT_BASE_URL.to_string();
            changed = true;
        } else if let Ok(normalized) = normalize_base_url(&self.base_url) {
            if normalized != self.base_url {
                self.base_url = normalized;
                changed = true;
            }
        }

        if let Some(legacy_key) = self.api_key.take() {
            if self.keys.is_empty() {
                if let Ok(clean) = sanitize_api_key(&legacy_key) {
                    self.keys.push(KeyEntry {
                        id: LEGACY_KEY_ID.to_string(),
                        label: None,
                        api_key: clean,
                        base_url: None,
                    });
                    self.active_key_id = Some(LEGACY_KEY_ID.to_string());
                    changed = true;
                }
            } else {
                changed = true;
            }
        }

        // 确保 active_key_id 始终指向存在的 Key（列表为空时为 None）
        let active_valid = self
            .active_key_id
            .as_deref()
            .map(|id| self.keys.iter().any(|k| k.id == id))
            .unwrap_or(false);
        if !active_valid {
            self.active_key_id = self.keys.first().map(|k| k.id.clone());
            changed = true;
        }

        changed
    }

    pub fn active_key(&self) -> Option<&KeyEntry> {
        let id = self.active_key_id.as_deref()?;
        self.keys.iter().find(|k| k.id == id)
    }

    pub fn find_key(&self, id: &str) -> Option<&KeyEntry> {
        self.keys.iter().find(|k| k.id == id)
    }

    pub fn find_key_mut(&mut self, id: &str) -> Option<&mut KeyEntry> {
        self.keys.iter_mut().find(|k| k.id == id)
    }

    pub fn remove_key(&mut self, id: &str) -> bool {
        let Some(pos) = self.keys.iter().position(|k| k.id == id) else {
            return false;
        };
        self.keys.remove(pos);
        if self.active_key_id.as_deref() == Some(id) {
            self.active_key_id = if self.keys.is_empty() {
                None
            } else {
                let next = pos.min(self.keys.len() - 1);
                Some(self.keys[next].id.clone())
            };
        }
        true
    }

    pub fn find_duplicate(&self, api_key: &str, base_url: &str) -> Option<&KeyEntry> {
        let norm_url = base_url.trim().trim_end_matches('/');
        self.keys.iter().find(|k| {
            k.api_key == api_key
                && k.effective_base_url(&self.base_url)
                    .trim()
                    .trim_end_matches('/')
                    == norm_url
        })
    }
}

pub fn effective_refresh_secs(configured_secs: u64, unlimited_quota: bool) -> i64 {
    let configured = i64::try_from(configured_secs).unwrap_or(MAX_REFRESH_SECS);
    let min_secs = if unlimited_quota {
        MIN_UNLIMITED_REFRESH_SECS
    } else {
        MIN_FIXED_REFRESH_SECS
    };
    configured.clamp(min_secs, MAX_REFRESH_SECS)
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
pub struct KeyCache {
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

impl Default for KeyCache {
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

impl KeyCache {
    pub fn currency_symbol_or_default(&self) -> &str {
        if self.currency_symbol.is_empty() {
            "¥"
        } else {
            self.currency_symbol.as_str()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppCache {
    #[serde(default)]
    pub entries: BTreeMap<String, KeyCache>,
    // 以下为 v0.1.0 单 Key 缓存兼容字段，读取时自动迁入 `entries`，保存时不再写入。
    #[serde(default, skip_serializing)]
    snapshot: Option<QuotaSnapshot>,
    #[serde(default, skip_serializing)]
    next_auto_refresh_at: i64,
    #[serde(default, skip_serializing, alias = "next_allowed_fetch_at")]
    next_allowed_fetch_at: i64,
    #[serde(default, skip_serializing)]
    rate_limited_until: i64,
    #[serde(default, skip_serializing)]
    quota_per_unit: Option<f64>,
    #[serde(default, skip_serializing)]
    usd_exchange_rate: Option<f64>,
    #[serde(default, skip_serializing)]
    currency_symbol: Option<String>,
    #[serde(default, skip_serializing)]
    status_fetched_at: i64,
}

impl AppCache {
    pub fn migrate_legacy(&mut self, cfg: &AppConfig) -> bool {
        let has_legacy = self.snapshot.is_some()
            || self.rate_limited_until > 0
            || self.next_auto_refresh_at > 0
            || self.next_allowed_fetch_at > 0;
        if !self.entries.is_empty() || !has_legacy {
            return false;
        }
        let Some(target_id) = cfg.active_key_id.clone() else {
            return false;
        };
        let migrated = KeyCache {
            snapshot: self.snapshot.take(),
            next_auto_refresh_at: self.next_auto_refresh_at.max(self.next_allowed_fetch_at),
            rate_limited_until: self.rate_limited_until,
            quota_per_unit: self.quota_per_unit.unwrap_or(DEFAULT_QUOTA_PER_UNIT),
            usd_exchange_rate: self.usd_exchange_rate.unwrap_or(DEFAULT_USD_EXCHANGE_RATE),
            currency_symbol: self
                .currency_symbol
                .take()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(default_currency_symbol),
            status_fetched_at: self.status_fetched_at,
        };
        self.next_auto_refresh_at = 0;
        self.next_allowed_fetch_at = 0;
        self.rate_limited_until = 0;
        self.status_fetched_at = 0;
        self.entries.insert(target_id, migrated);
        true
    }

    pub fn entry_for(&self, key_id: &str) -> Option<&KeyCache> {
        self.entries.get(key_id)
    }

    pub fn prune_to_keys(&mut self, keys: &[KeyEntry]) {
        self.entries.retain(|id, _| keys.iter().any(|k| k.id == *id));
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
    let mut cfg: AppConfig = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    cfg.migrate_and_normalize();
    cfg
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let body = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配置失败: {e}"))?;
    write_file_atomic(&config_path(), &body)
}

pub fn load_cache(cfg: &AppConfig) -> AppCache {
    let path = cache_path();
    let mut cache: AppCache = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    cache.migrate_legacy(cfg);
    cache.prune_to_keys(&cfg.keys);
    cache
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
    if let Some(rest) = s
        .strip_prefix("Bearer ")
        .or_else(|| s.strip_prefix("bearer "))
    {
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
    fn default_base_url_is_preset() {
        assert_eq!(DEFAULT_BASE_URL, "https://token.xjjj.co");
        assert_eq!(AppConfig::default().base_url, "https://token.xjjj.co");
    }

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
        assert_eq!(effective_refresh_secs(5, false), MIN_FIXED_REFRESH_SECS);
        assert_eq!(effective_refresh_secs(5, true), MIN_UNLIMITED_REFRESH_SECS);
        assert_eq!(effective_refresh_secs(180, true), 180);
    }

    #[test]
    fn migrates_legacy_single_key_config_and_cache() {
        let mut cfg: AppConfig = serde_json::from_str(
            r#"{"base_url":"","api_key":"sk-legacy123456","refresh_interval_secs":300}"#,
        )
        .unwrap();
        assert!(cfg.migrate_and_normalize());
        assert_eq!(cfg.base_url, DEFAULT_BASE_URL);
        assert_eq!(cfg.keys.len(), 1);
        assert_eq!(cfg.active_key().unwrap().api_key, "sk-legacy123456");

        let mut cache: AppCache = serde_json::from_str(
            r#"{
                "snapshot": {
                    "plan_title": "Pro Plan",
                    "subscription_id": 1,
                    "username": "alice",
                    "user_id": 2,
                    "token_name": "main",
                    "unlimited_quota": true,
                    "total_cny": 100.0,
                    "used_cny": 40.0,
                    "remain_cny": 60.0,
                    "last_used_at": 1700000000,
                    "fetched_at": 1700000100,
                    "source": "token_log"
                },
                "next_auto_refresh_at": 1700000400,
                "rate_limited_until": 0,
                "quota_per_unit": 500000.0,
                "usd_exchange_rate": 7.0,
                "currency_symbol": "¥",
                "status_fetched_at": 1700000050
            }"#,
        )
        .unwrap();
        assert!(cache.migrate_legacy(&cfg));
        let active_id = cfg.active_key_id.as_deref().unwrap();
        let entry = cache.entry_for(active_id).unwrap();
        assert_eq!(entry.snapshot.as_ref().unwrap().remain_cny, Some(60.0));
        assert_eq!(entry.next_auto_refresh_at, 1700000400);

        // 序列化不再输出旧版顶级字段
        let saved_cfg: serde_json::Value = serde_json::to_value(&cfg).unwrap();
        assert!(saved_cfg.get("api_key").is_none());
        assert!(saved_cfg.get("keys").is_some());
        let saved_cache: serde_json::Value = serde_json::to_value(&cache).unwrap();
        assert!(saved_cache.get("snapshot").is_none());
        assert!(saved_cache.get("entries").is_some());
    }

    #[test]
    fn manages_multiple_keys_and_active_fallback() {
        let mut cfg = AppConfig::default();
        let k1 = KeyEntry {
            id: "k1".to_string(),
            label: Some("主力".to_string()),
            api_key: "sk-11111111111111".to_string(),
            base_url: None,
        };
        let k2 = KeyEntry {
            id: "k2".to_string(),
            label: None,
            api_key: "sk-22222222222222".to_string(),
            base_url: Some("https://other.example.com".to_string()),
        };
        cfg.keys.push(k1);
        cfg.keys.push(k2);
        cfg.active_key_id = Some("k1".to_string());

        assert_eq!(cfg.active_key().unwrap().display_name(None), "主力");
        assert_eq!(
            cfg.find_key("k2").unwrap().effective_base_url(&cfg.base_url),
            "https://other.example.com"
        );
        assert!(cfg.find_duplicate("sk-11111111111111", DEFAULT_BASE_URL).is_some());
        assert!(cfg.find_duplicate("sk-11111111111111", "https://other.example.com").is_none());

        assert!(cfg.remove_key("k1"));
        assert_eq!(cfg.active_key_id.as_deref(), Some("k2"));
        assert!(cfg.remove_key("k2"));
        assert_eq!(cfg.active_key_id, None);
    }

    #[test]
    fn masks_api_key_for_display() {
        assert_eq!(mask_api_key("sk-1234567890abcdefghijklmnop1234"), "sk-123…1234");
        assert_eq!(mask_api_key("short"), "short");
    }
}

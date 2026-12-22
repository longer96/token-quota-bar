#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod dialog;
mod icon;
mod menu_card;
mod store;

use api::{fetch_quota, format_duration, FetchOutcome};
use chrono::{DateTime, Local, TimeZone, Utc};
use icon::{build_ring_icon, resize_macos_status_icon, BadgeColor, RingState};
#[cfg(target_os = "macos")]
use menu_card::StatusTone;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use store::{
    acquire_single_instance_lock, generate_key_id, load_cache, load_config, mask_api_key,
    normalize_base_url, sanitize_api_key, save_cache, save_config, AppCache, AppConfig, KeyCache,
    KeyEntry, QuotaSnapshot, DEFAULT_BASE_URL,
};
#[cfg(any(target_os = "macos", test))]
use store::QuotaSource;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
#[cfg(not(target_os = "macos"))]
use tray_icon::menu::CheckMenuItem;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{TrayIcon, TrayIconBuilder};

const ID_REFRESH_ALL: &str = "refresh_all";
const ID_ADD_KEY: &str = "add_key";
const ID_SET_DEFAULT_URL: &str = "set_default_url";
const ID_OPEN_WALLET: &str = "open_wallet";
const ID_QUIT: &str = "quit";

const KEY_ID_SELECT_PREFIX: &str = "key:select:";
const KEY_ID_REFRESH_PREFIX: &str = "key:refresh:";
const KEY_ID_RENAME_PREFIX: &str = "key:rename:";
const KEY_ID_EDIT_KEY_PREFIX: &str = "key:edit_key:";
const KEY_ID_EDIT_URL_PREFIX: &str = "key:edit_url:";
const KEY_ID_WALLET_PREFIX: &str = "key:wallet:";
const KEY_ID_DELETE_PREFIX: &str = "key:delete:";

#[derive(Debug)]
enum UserEvent {
    MenuClicked(String),
    RefreshFinished {
        key_id: String,
        generation: u64,
        updated_cache: Box<KeyCache>,
        outcome: Box<FetchOutcome>,
    },
    Tick,
    DialogClosed(Option<DialogAction>),
}

#[derive(Debug)]
enum DialogAction {
    KeyAdded(String),
    DefaultUrlUpdated(String),
    KeyRenamed {
        key_id: String,
        label: Option<String>,
    },
    KeySecretUpdated {
        key_id: String,
        api_key: String,
    },
    KeyUrlUpdated {
        key_id: String,
        base_url: Option<String>,
    },
    KeyDeleted {
        key_id: String,
    },
}

struct SharedState {
    config: AppConfig,
    cache: AppCache,
    generations: HashMap<String, u64>,
    in_flight_keys: HashSet<String>,
    last_messages: HashMap<String, String>,
    global_message: Option<String>,
    dialog_open: bool,
}

impl SharedState {
    fn key_generation(&self, key_id: &str) -> u64 {
        self.generations.get(key_id).copied().unwrap_or(0)
    }

    fn bump_key_generation(&mut self, key_id: &str) -> u64 {
        let next = self.key_generation(key_id) + 1;
        self.generations.insert(key_id.to_string(), next);
        self.in_flight_keys.remove(key_id);
        next
    }

    fn is_key_loading(&self, key_id: &str) -> bool {
        self.in_flight_keys.contains(key_id)
    }

    fn active_key(&self) -> Option<&KeyEntry> {
        self.config.active_key()
    }
}

#[cfg(not(target_os = "macos"))]
enum InlineKeyItem {
    Check(CheckMenuItem),
    Label(MenuItem),
}

struct MenuHandles {
    #[cfg(target_os = "macos")]
    card_list: Option<menu_card::MacMenuCardList>,
    #[cfg(not(target_os = "macos"))]
    menu: Menu,
    #[cfg(not(target_os = "macos"))]
    inline_key_items: Vec<InlineKeyItem>,
    #[cfg(not(target_os = "macos"))]
    last_inline_sig: String,
    refresh_all_item: MenuItem,
    keys_submenu: Submenu,
    last_keys_signature: String,
    last_ring: Option<RingState>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--once" || a == "-1") {
        let force = args.iter().any(|a| a == "--force");
        let all = args.iter().any(|a| a == "--all");
        run_once(force, all);
        return;
    }
    run_tray_app();
}

fn run_once(force: bool, all: bool) {
    let cfg = load_config();
    if cfg.keys.is_empty() {
        eprintln!(
            "尚未添加 API Key。请先启动状态栏应用添加，或编辑 {:?}",
            store::config_path()
        );
        std::process::exit(1);
    }

    let mut cache = load_cache(&cfg);
    let active_id = cfg.active_key_id.as_deref();
    let mut had_fatal = false;

    for (idx, entry) in cfg.keys.iter().enumerate() {
        let is_active = Some(entry.id.as_str()) == active_id;
        let should_fetch = all || is_active;
        let key_cache = cache.entries.entry(entry.id.clone()).or_default();
        let sym = key_cache.currency_symbol_or_default().to_string();

        let mode = if should_fetch {
            let base_url = entry.effective_base_url(&cfg.base_url);
            match fetch_quota(
                base_url,
                &entry.api_key,
                cfg.refresh_interval_secs,
                key_cache,
                force,
            ) {
                FetchOutcome::Updated => "实时".to_string(),
                FetchOutcome::RateLimited(msg) => {
                    if key_cache.snapshot.is_some() {
                        format!("缓存（{msg}）")
                    } else {
                        had_fatal = had_fatal || is_active;
                        msg
                    }
                }
                FetchOutcome::Error(e) => {
                    had_fatal = had_fatal || is_active;
                    format!("查询失败: {e}")
                }
            }
        } else {
            "缓存".to_string()
        };

        if idx > 0 {
            println!("---");
        }
        let marker = if is_active { " [当前]" } else { "" };
        let name = entry.display_name(key_cache.snapshot.as_ref());
        println!(
            "Key: {name}{marker} ({} · {})",
            mask_api_key(&entry.api_key),
            short_host(entry.effective_base_url(&cfg.base_url))
        );
        println!("状态: {mode}");
        if let Some(s) = key_cache.snapshot.as_ref() {
            println!("套餐: {}", format_plan_line(s));
            println!("额度: {}", format_quota_line(s, &sym));
            println!("{}", format_account_line(s));
            if let Some(ts) = s.last_used_at {
                println!("最近调用: {}", format_ts(ts));
            }
        }
    }

    let _ = save_cache(&cache);
    if had_fatal {
        std::process::exit(1);
    }
}

fn run_tray_app() {
    let mut instance_lock = match acquire_single_instance_lock() {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => return,
        Err(e) => {
            eprintln!("{e}");
            return;
        }
    };

    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
        dialog::install_macos_edit_menu();
    }

    let proxy = event_loop.create_proxy();

    let cfg = load_config();
    let cache = load_cache(&cfg);
    let state = Arc::new(Mutex::new(SharedState {
        config: cfg,
        cache,
        generations: HashMap::new(),
        in_flight_keys: HashSet::new(),
        last_messages: HashMap::new(),
        global_message: None,
        dialog_open: false,
    }));

    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let _ = menu_proxy.send_event(UserEvent::MenuClicked(event.id.0));
    }));

    // 每 60 秒唤醒检查各个 Key 是否到达自动刷新周期
    let tick_proxy = proxy.clone();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(60));
        if tick_proxy.send_event(UserEvent::Tick).is_err() {
            break;
        }
    });

    let mut tray_holder: Option<(TrayIcon, MenuHandles)> = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                let (tray, mut handles) = create_tray(proxy.clone());
                let due_ids = {
                    let guard = state.lock().expect("state lock");
                    update_tray_ui(&tray, &mut handles, &guard);
                    collect_due_key_ids(&guard)
                };
                tray_holder = Some((tray, handles));

                if !due_ids.is_empty() {
                    spawn_refresh_batch(Arc::clone(&state), proxy.clone(), due_ids, false);
                    if let Some((tray, handles)) = tray_holder.as_mut() {
                        let guard = state.lock().expect("state lock");
                        update_tray_ui(tray, handles, &guard);
                    }
                }
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::MenuClicked(id) => {
                    if let Some(key_id) = id.strip_prefix(KEY_ID_SELECT_PREFIX) {
                        let should_refresh = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.config.find_key(key_id).is_none() {
                                return;
                            }
                            guard.config.active_key_id = Some(key_id.to_string());
                            guard.global_message = save_config(&guard.config).err();
                            if let Some((tray, handles)) = tray_holder.as_mut() {
                                update_tray_ui(tray, handles, &guard);
                            }
                            let now = Utc::now().timestamp();
                            let kc = guard.cache.entry_for(key_id);
                            let needs_fetch = match kc {
                                None => true,
                                Some(c) => {
                                    now >= c.rate_limited_until
                                        && (c.snapshot.is_none() || now >= c.next_auto_refresh_at)
                                }
                            };
                            needs_fetch && !guard.is_key_loading(key_id)
                        };
                        if should_refresh {
                            spawn_refresh_key(
                                Arc::clone(&state),
                                proxy.clone(),
                                key_id.to_string(),
                                false,
                            );
                            if let Some((tray, handles)) = tray_holder.as_mut() {
                                let guard = state.lock().expect("state lock");
                                update_tray_ui(tray, handles, &guard);
                            }
                        }
                        return;
                    }

                    if let Some(key_id) = id.strip_prefix(KEY_ID_REFRESH_PREFIX) {
                        spawn_refresh_key(
                            Arc::clone(&state),
                            proxy.clone(),
                            key_id.to_string(),
                            true,
                        );
                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            let guard = state.lock().expect("state lock");
                            update_tray_ui(tray, handles, &guard);
                        }
                        return;
                    }

                    if let Some(key_id) = id.strip_prefix(KEY_ID_RENAME_PREFIX) {
                        let info = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.dialog_open {
                                return;
                            }
                            let Some(entry) = guard.config.find_key(key_id) else {
                                return;
                            };
                            let snap = guard
                                .cache
                                .entry_for(key_id)
                                .and_then(|c| c.snapshot.as_ref());
                            let current = entry
                                .label
                                .clone()
                                .or_else(|| snap.and_then(|s| s.token_name.clone()))
                                .unwrap_or_default();
                            let disp = entry.display_name(snap);
                            guard.dialog_open = true;
                            (key_id.to_string(), current, disp)
                        };
                        dispatch_dialog(&proxy, move || {
                            let (kid, current, disp) = info;
                            dialog::prompt_input_allow_empty(
                                "修改备注名",
                                &format!("为「{disp}」设置备注名（留空恢复接口 Key 名）："),
                                &current,
                            )
                            .map(|label| DialogAction::KeyRenamed { key_id: kid, label })
                        });
                        return;
                    }

                    if let Some(key_id) = id.strip_prefix(KEY_ID_EDIT_KEY_PREFIX) {
                        let info = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.dialog_open {
                                return;
                            }
                            let Some(entry) = guard.config.find_key(key_id) else {
                                return;
                            };
                            let snap = guard
                                .cache
                                .entry_for(key_id)
                                .and_then(|c| c.snapshot.as_ref());
                            let api_key = entry.api_key.clone();
                            let disp = entry.display_name(snap);
                            guard.dialog_open = true;
                            (key_id.to_string(), api_key, disp)
                        };
                        dispatch_dialog(&proxy, move || {
                            let (kid, current, disp) = info;
                            dialog::prompt_input(
                                "修改 API Key",
                                &format!("编辑「{disp}」的 API Key（sk-...）："),
                                &current,
                            )
                            .map(|api_key| DialogAction::KeySecretUpdated {
                                key_id: kid,
                                api_key,
                            })
                        });
                        return;
                    }

                    if let Some(key_id) = id.strip_prefix(KEY_ID_EDIT_URL_PREFIX) {
                        let info = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.dialog_open {
                                return;
                            }
                            let Some(entry) = guard.config.find_key(key_id) else {
                                return;
                            };
                            let snap = guard
                                .cache
                                .entry_for(key_id)
                                .and_then(|c| c.snapshot.as_ref());
                            let eff = entry.effective_base_url(&guard.config.base_url).to_string();
                            let disp = entry.display_name(snap);
                            guard.dialog_open = true;
                            (key_id.to_string(), eff, disp)
                        };
                        dispatch_dialog(&proxy, move || {
                            let (kid, eff, disp) = info;
                            dialog::prompt_input_allow_empty(
                                "修改服务地址",
                                &format!("编辑「{disp}」的服务地址（留空恢复默认地址）："),
                                &eff,
                            )
                            .map(|base_url| DialogAction::KeyUrlUpdated {
                                key_id: kid,
                                base_url,
                            })
                        });
                        return;
                    }

                    if let Some(key_id) = id.strip_prefix(KEY_ID_WALLET_PREFIX) {
                        let base = {
                            let guard = state.lock().expect("state lock");
                            let Some(entry) = guard.config.find_key(key_id) else {
                                return;
                            };
                            entry
                                .effective_base_url(&guard.config.base_url)
                                .trim_end_matches('/')
                                .to_string()
                        };
                        let _ = open::that(format!("{base}/wallet"));
                        return;
                    }

                    if let Some(key_id) = id.strip_prefix(KEY_ID_DELETE_PREFIX) {
                        let info = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.dialog_open {
                                return;
                            }
                            let Some(entry) = guard.config.find_key(key_id) else {
                                return;
                            };
                            let snap = guard
                                .cache
                                .entry_for(key_id)
                                .and_then(|c| c.snapshot.as_ref());
                            let disp = entry.display_name(snap);
                            guard.dialog_open = true;
                            (key_id.to_string(), disp)
                        };
                        dispatch_dialog(&proxy, move || {
                            let (kid, disp) = info;
                            if dialog::confirm("删除 API Key", &format!("确定要删除「{disp}」吗？"))
                            {
                                Some(DialogAction::KeyDeleted { key_id: kid })
                            } else {
                                None
                            }
                        });
                        return;
                    }

                    match id.as_str() {
                        ID_REFRESH_ALL => {
                            let ids: Vec<String> = {
                                let mut guard = state.lock().expect("state lock");
                                guard.global_message = None;
                                guard.config.keys.iter().map(|k| k.id.clone()).collect()
                            };
                            if !ids.is_empty() {
                                spawn_refresh_batch(Arc::clone(&state), proxy.clone(), ids, true);
                            }
                            if let Some((tray, handles)) = tray_holder.as_mut() {
                                let guard = state.lock().expect("state lock");
                                update_tray_ui(tray, handles, &guard);
                            }
                        }
                        ID_ADD_KEY => {
                            let default_host = {
                                let mut guard = state.lock().expect("state lock");
                                if guard.dialog_open {
                                    return;
                                }
                                guard.dialog_open = true;
                                short_host(&guard.config.base_url).to_string()
                            };
                            dispatch_dialog(&proxy, move || {
                                dialog::prompt_input(
                                    "添加 API Key",
                                    &format!("请输入 API Key（sk-...），默认使用 {default_host}："),
                                    "",
                                )
                                .map(DialogAction::KeyAdded)
                            });
                        }
                        ID_SET_DEFAULT_URL => {
                            let current_url = {
                                let mut guard = state.lock().expect("state lock");
                                if guard.dialog_open {
                                    return;
                                }
                                guard.dialog_open = true;
                                if guard.config.base_url.trim().is_empty() {
                                    DEFAULT_BASE_URL.to_string()
                                } else {
                                    guard.config.base_url.clone()
                                }
                            };
                            dispatch_dialog(&proxy, move || {
                                dialog::prompt_input(
                                    "默认服务地址",
                                    "请输入默认的 New API 服务地址：",
                                    &current_url,
                                )
                                .map(DialogAction::DefaultUrlUpdated)
                            });
                        }
                        ID_OPEN_WALLET => {
                            let base = {
                                let guard = state.lock().expect("state lock");
                                guard
                                    .active_key()
                                    .map(|k| k.effective_base_url(&guard.config.base_url))
                                    .unwrap_or(guard.config.base_url.as_str())
                                    .trim_end_matches('/')
                                    .to_string()
                            };
                            let _ = open::that(format!("{base}/wallet"));
                        }
                        ID_QUIT => {
                            tray_holder = None;
                            drop(instance_lock.take());
                            *control_flow = ControlFlow::Exit;
                        }
                        _ => {}
                    }
                }
                UserEvent::DialogClosed(action) => {
                    let mut refresh_ids: Vec<String> = Vec::new();
                    {
                        let mut guard = state.lock().expect("state lock");
                        guard.dialog_open = false;

                        if let Some(action) = action {
                            match action {
                                DialogAction::KeyAdded(raw_key) => {
                                    match sanitize_api_key(&raw_key) {
                                        Ok(clean_key) => {
                                            let base_url = guard.config.base_url.clone();
                                            if let Some(existing_id) = guard
                                                .config
                                                .find_duplicate(&clean_key, &base_url)
                                                .map(|k| k.id.clone())
                                            {
                                                guard.config.active_key_id =
                                                    Some(existing_id.clone());
                                                guard.global_message =
                                                    Some("该 Key 已存在，已切换至此 Key".to_string());
                                                let _ = save_config(&guard.config);
                                                refresh_ids.push(existing_id);
                                            } else {
                                                let new_id = generate_key_id(&guard.config.keys);
                                                guard.config.keys.push(KeyEntry {
                                                    id: new_id.clone(),
                                                    label: None,
                                                    api_key: clean_key,
                                                    base_url: None,
                                                });
                                                guard.config.active_key_id = Some(new_id.clone());
                                                guard.global_message =
                                                    save_config(&guard.config).err();
                                                refresh_ids.push(new_id);
                                            }
                                        }
                                        Err(e) => {
                                            guard.global_message = Some(e);
                                        }
                                    }
                                }
                                DialogAction::DefaultUrlUpdated(raw_url) => {
                                    match normalize_base_url(&raw_url) {
                                        Ok(url) => {
                                            let changed = guard.config.base_url != url;
                                            if changed {
                                                guard.config.base_url = url;
                                                let affected: Vec<String> = guard
                                                    .config
                                                    .keys
                                                    .iter()
                                                    .filter(|k| k.base_url.is_none())
                                                    .map(|k| k.id.clone())
                                                    .collect();
                                                for kid in &affected {
                                                    guard.bump_key_generation(kid);
                                                    guard.cache.entries.remove(kid);
                                                    guard.last_messages.remove(kid);
                                                }
                                                refresh_ids = affected;
                                            }
                                            guard.global_message = save_config(&guard.config)
                                                .and_then(|_| save_cache(&guard.cache))
                                                .err();
                                        }
                                        Err(err) => {
                                            guard.global_message = Some(err);
                                        }
                                    }
                                }
                                DialogAction::KeyRenamed { key_id, label } => {
                                    if let Some(entry) = guard.config.find_key_mut(&key_id) {
                                        entry.label = label
                                            .map(|s| s.trim().to_string())
                                            .filter(|s| !s.is_empty());
                                        guard.global_message = save_config(&guard.config).err();
                                    }
                                }
                                DialogAction::KeySecretUpdated { key_id, api_key } => {
                                    match sanitize_api_key(&api_key) {
                                        Ok(clean_key) => {
                                            let changed = guard
                                                .config
                                                .find_key(&key_id)
                                                .map(|k| k.api_key != clean_key)
                                                .unwrap_or(false);
                                            if let Some(entry) = guard.config.find_key_mut(&key_id) {
                                                entry.api_key = clean_key;
                                            }
                                            if changed {
                                                guard.bump_key_generation(&key_id);
                                                guard.cache.entries.remove(&key_id);
                                                guard.last_messages.remove(&key_id);
                                            }
                                            guard.global_message = save_config(&guard.config)
                                                .and_then(|_| save_cache(&guard.cache))
                                                .err();
                                            refresh_ids.push(key_id);
                                        }
                                        Err(e) => {
                                            guard.global_message = Some(e);
                                        }
                                    }
                                }
                                DialogAction::KeyUrlUpdated { key_id, base_url } => {
                                    let parsed: Result<Option<String>, String> = match base_url {
                                        None => Ok(None),
                                        Some(raw) => normalize_base_url(&raw).map(Some),
                                    };
                                    match parsed {
                                        Ok(new_override) => {
                                            let changed = guard
                                                .config
                                                .find_key(&key_id)
                                                .map(|k| k.base_url != new_override)
                                                .unwrap_or(false);
                                            if let Some(entry) = guard.config.find_key_mut(&key_id) {
                                                entry.base_url = new_override;
                                            }
                                            if changed {
                                                guard.bump_key_generation(&key_id);
                                                guard.cache.entries.remove(&key_id);
                                                guard.last_messages.remove(&key_id);
                                                refresh_ids.push(key_id);
                                            }
                                            guard.global_message = save_config(&guard.config)
                                                .and_then(|_| save_cache(&guard.cache))
                                                .err();
                                        }
                                        Err(e) => {
                                            guard.global_message = Some(e);
                                        }
                                    }
                                }
                                DialogAction::KeyDeleted { key_id } => {
                                    guard.bump_key_generation(&key_id);
                                    guard.config.remove_key(&key_id);
                                    guard.cache.entries.remove(&key_id);
                                    guard.last_messages.remove(&key_id);
                                    guard.global_message = save_config(&guard.config)
                                        .and_then(|_| save_cache(&guard.cache))
                                        .err();
                                }
                            }
                        }

                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            update_tray_ui(tray, handles, &guard);
                        }
                    }

                    if !refresh_ids.is_empty() {
                        spawn_refresh_batch(Arc::clone(&state), proxy.clone(), refresh_ids, true);
                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            let guard = state.lock().expect("state lock");
                            update_tray_ui(tray, handles, &guard);
                        }
                    }
                }
                UserEvent::RefreshFinished {
                    key_id,
                    generation,
                    updated_cache,
                    outcome,
                } => {
                    let mut guard = state.lock().expect("state lock");
                    if generation != guard.key_generation(&key_id)
                        || guard.config.find_key(&key_id).is_none()
                    {
                        return;
                    }
                    guard.in_flight_keys.remove(&key_id);
                    guard.cache.entries.insert(key_id.clone(), *updated_cache);
                    let save_err = save_cache(&guard.cache).err();

                    match *outcome {
                        FetchOutcome::Updated => {
                            guard.last_messages.remove(&key_id);
                            if save_err.is_some() {
                                guard.global_message = save_err;
                            }
                        }
                        FetchOutcome::RateLimited(message) => {
                            guard.last_messages.insert(key_id, message);
                        }
                        FetchOutcome::Error(err) => {
                            guard.last_messages.insert(key_id, err);
                        }
                    }
                    if let Some((tray, handles)) = tray_holder.as_mut() {
                        update_tray_ui(tray, handles, &guard);
                    }
                }
                UserEvent::Tick => {
                    let due_ids = {
                        let guard = state.lock().expect("state lock");
                        collect_due_key_ids(&guard)
                    };
                    if !due_ids.is_empty() {
                        spawn_refresh_batch(Arc::clone(&state), proxy.clone(), due_ids, false);
                    }
                    if let Some((tray, handles)) = tray_holder.as_mut() {
                        let guard = state.lock().expect("state lock");
                        update_tray_ui(tray, handles, &guard);
                    }
                }
            },
            _ => {}
        }
    });
}

/// macOS 主线程瞬时弹出 NSAlert（<10ms），Windows 在后台线程启动 WinForms 弹窗避免阻塞托盘。
fn dispatch_dialog(
    proxy: &EventLoopProxy<UserEvent>,
    f: impl FnOnce() -> Option<DialogAction> + Send + 'static,
) {
    #[cfg(target_os = "macos")]
    {
        let res = f();
        let _ = proxy.send_event(UserEvent::DialogClosed(res));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let current_proxy = proxy.clone();
        thread::spawn(move || {
            let res = f();
            let _ = current_proxy.send_event(UserEvent::DialogClosed(res));
        });
    }
}

fn collect_due_key_ids(state: &SharedState) -> Vec<String> {
    let now = Utc::now().timestamp();
    state
        .config
        .keys
        .iter()
        .filter(|entry| {
            if state.is_key_loading(&entry.id) {
                return false;
            }
            match state.cache.entry_for(&entry.id) {
                None => true,
                Some(c) => {
                    let next_due = c.next_auto_refresh_at.max(c.rate_limited_until);
                    now >= next_due
                }
            }
        })
        .map(|k| k.id.clone())
        .collect()
}

fn spawn_refresh_key(
    state: Arc<Mutex<SharedState>>,
    proxy: EventLoopProxy<UserEvent>,
    key_id: String,
    is_manual: bool,
) {
    spawn_refresh_batch(state, proxy, vec![key_id], is_manual);
}

fn spawn_refresh_batch(
    state: Arc<Mutex<SharedState>>,
    proxy: EventLoopProxy<UserEvent>,
    key_ids: Vec<String>,
    is_manual: bool,
) {
    let mut jobs = Vec::new();
    {
        let mut guard = state.lock().expect("state lock");
        let interval = guard.config.refresh_interval_secs;
        let global_url = guard.config.base_url.clone();
        for key_id in key_ids {
            if guard.is_key_loading(&key_id) {
                continue;
            }
            let Some(entry) = guard.config.find_key(&key_id) else {
                continue;
            };
            let base_url = entry.effective_base_url(&global_url).to_string();
            let api_key = entry.api_key.clone();
            let cache_clone = guard.cache.entry_for(&key_id).cloned().unwrap_or_default();
            let generation = guard.key_generation(&key_id);
            guard.in_flight_keys.insert(key_id.clone());
            jobs.push((key_id, generation, base_url, api_key, interval, cache_clone));
        }
    }

    if jobs.is_empty() {
        return;
    }

    thread::spawn(move || {
        for (idx, (key_id, generation, base_url, api_key, interval, mut cache_clone)) in
            jobs.into_iter().enumerate()
        {
            if idx > 0 {
                // 多 Key 连续刷新稍作错峰，减少同站点并发限流概率
                thread::sleep(Duration::from_millis(450));
            }
            let outcome = fetch_quota(&base_url, &api_key, interval, &mut cache_clone, is_manual);
            let _ = proxy.send_event(UserEvent::RefreshFinished {
                key_id,
                generation,
                updated_cache: Box::new(cache_clone),
                outcome: Box::new(outcome),
            });
        }
    });
}

fn create_tray(#[allow(unused_variables)] proxy: EventLoopProxy<UserEvent>) -> (TrayIcon, MenuHandles) {
    let menu = Menu::new();

    let sep1 = PredefinedMenuItem::separator();
    let refresh_all_item = MenuItem::with_id(ID_REFRESH_ALL, "立即刷新全部", false, None);
    let keys_submenu = Submenu::new("管理 Key (0)", true);
    let add_key = MenuItem::with_id(ID_ADD_KEY, "添加 API Key...", true, None);
    let set_url = MenuItem::with_id(ID_SET_DEFAULT_URL, "默认服务地址...", true, None);
    let open_wallet = MenuItem::with_id(ID_OPEN_WALLET, "打开钱包页面", true, None);
    let sep2 = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id(ID_QUIT, "退出", true, None);

    let _ = menu.append_items(&[
        &sep1,
        &refresh_all_item,
        &keys_submenu,
        &add_key,
        &set_url,
        &open_wallet,
        &sep2,
        &quit,
    ]);

    #[cfg(target_os = "macos")]
    let card_list = menu_card::MacMenuCardList::attach_to_menu(&menu, move |action_id| {
        let _ = proxy.send_event(UserEvent::MenuClicked(action_id.to_string()));
    });

    let icon = build_ring_icon(RingState::Empty);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_tooltip("Token 额度")
        .with_icon(icon)
        .build()
        .expect("failed to build tray icon");

    resize_macos_status_icon(21.5);

    (
        tray,
        MenuHandles {
            #[cfg(target_os = "macos")]
            card_list,
            #[cfg(not(target_os = "macos"))]
            menu,
            #[cfg(not(target_os = "macos"))]
            inline_key_items: Vec::new(),
            #[cfg(not(target_os = "macos"))]
            last_inline_sig: String::new(),
            refresh_all_item,
            keys_submenu,
            last_keys_signature: String::new(),
            last_ring: Some(RingState::Empty),
        },
    )
}

fn update_tray_ui(tray: &TrayIcon, handles: &mut MenuHandles, state: &SharedState) {
    let now = Utc::now().timestamp();
    let key_count = state.config.keys.len();

    handles.refresh_all_item.set_enabled(key_count > 0);
    handles.keys_submenu.set_text(format!("管理 Key ({key_count})"));

    rebuild_manage_submenu_if_changed(
        &handles.keys_submenu,
        &mut handles.last_keys_signature,
        state,
    );

    let active_entry = state.active_key();
    let active_cache = active_entry.and_then(|e| state.cache.entry_for(&e.id));
    let active_snap = active_cache.and_then(|c| c.snapshot.as_ref());
    let active_sym = active_cache
        .map(KeyCache::currency_symbol_or_default)
        .unwrap_or("¥");
    let active_loading = active_entry
        .map(|e| state.is_key_loading(&e.id))
        .unwrap_or(false);
    let active_limited = active_cache
        .map(|c| c.rate_limited_until > now)
        .unwrap_or(false);
    let active_err = active_entry.and_then(|e| state.last_messages.get(&e.id));

    let ring_state = compute_ring_state(
        active_entry.is_some(),
        active_snap,
        active_loading,
        active_limited,
        active_err.is_some() || state.global_message.is_some(),
    );

    if handles.last_ring != Some(ring_state) {
        let _ = tray.set_icon(Some(build_ring_icon(ring_state)));
        resize_macos_status_icon(21.5);
        handles.last_ring = Some(ring_state);
    }

    let tooltip = if let Some(entry) = active_entry {
        let disp = entry.display_name(active_snap);
        if let Some(snap) = active_snap {
            format!(
                "{disp} · {} · {}",
                format_plan_line(snap),
                format_quota_line(snap, active_sym)
            )
        } else if active_loading {
            format!("{disp}：查询中...")
        } else {
            format!("{disp}：暂不可用")
        }
    } else {
        "Token 额度：未添加 API Key".to_string()
    };

    #[cfg(target_os = "macos")]
    tray.set_title(None::<&str>);
    let _ = tray.set_tooltip(Some(&tooltip));

    #[cfg(target_os = "macos")]
    {
        if let Some(card_list) = handles.card_list.as_mut() {
            let cards = build_card_data_list(state, now);
            card_list.sync(&cards);
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        rebuild_inline_items_windows(
            &handles.menu,
            &mut handles.inline_key_items,
            &mut handles.last_inline_sig,
            state,
            now,
        );
    }
}

fn compute_ring_state(
    has_entry: bool,
    snap: Option<&QuotaSnapshot>,
    is_loading: bool,
    is_rate_limited: bool,
    has_error: bool,
) -> RingState {
    let badge = if is_rate_limited {
        Some(BadgeColor::Warning)
    } else if has_error {
        Some(BadgeColor::Error)
    } else {
        None
    };

    if !has_entry {
        RingState::Empty
    } else if let Some(snap) = snap {
        match snap.used_percent() {
            Some(pct) => RingState::Progress {
                used_pct: pct.round().clamp(0.0, 999.0) as u16,
                badge,
            },
            None => RingState::Unlimited { badge },
        }
    } else if is_loading {
        RingState::Loading
    } else {
        RingState::Error
    }
}

#[cfg(target_os = "macos")]
fn build_card_data_list(state: &SharedState, now: i64) -> Vec<menu_card::KeyCardData> {
    if state.config.keys.is_empty() {
        let status = state
            .global_message
            .clone()
            .unwrap_or_else(|| {
                format!(
                    "默认 {} · 点击下方「添加 API Key...」",
                    short_host(&state.config.base_url)
                )
            });
        let tone = if state.global_message.is_some() {
            StatusTone::Error
        } else {
            StatusTone::Normal
        };
        return vec![menu_card::KeyCardData {
            key_id: None,
            is_active: false,
            is_loading: false,
            title: "未添加 API Key".to_string(),
            subtitle: format!("预设 {}", short_host(&state.config.base_url)),
            left_metric: "剩 --".to_string(),
            right_metric: "已用 --".to_string(),
            status,
            status_tone: tone,
            ring_state: RingState::Empty,
        }];
    }

    let mut out = Vec::with_capacity(state.config.keys.len());
    for entry in &state.config.keys {
        let is_active = state.config.active_key_id.as_deref() == Some(entry.id.as_str());
        let kc = state.cache.entry_for(&entry.id);
        let snap = kc.and_then(|c| c.snapshot.as_ref());
        let sym = kc.map(KeyCache::currency_symbol_or_default).unwrap_or("¥");
        let is_loading = state.is_key_loading(&entry.id);
        let rate_limited_until = kc.map(|c| c.rate_limited_until).unwrap_or(0);
        let is_rate_limited = rate_limited_until > now;
        let err_msg = state.last_messages.get(&entry.id).map(String::as_str);

        let global_for_this = if is_active {
            state.global_message.as_deref()
        } else {
            None
        };

        let (status, status_tone) = if is_loading {
            ("查询中...".to_string(), StatusTone::Normal)
        } else if let Some(g) = global_for_this {
            let tone = if g.contains("已切换") {
                StatusTone::Warning
            } else {
                StatusTone::Error
            };
            (g.to_string(), tone)
        } else if is_rate_limited {
            let rem = rate_limited_until - now;
            (
                format!(
                    "限流中 · {} 后恢复（{}）",
                    format_duration(rem),
                    format_ts_hm(rate_limited_until)
                ),
                StatusTone::Warning,
            )
        } else if let Some(err) = err_msg {
            (err.to_string(), StatusTone::Error)
        } else if let Some(snap) = snap {
            let text = match (snap.source, snap.last_used_at) {
                (QuotaSource::TokenLog, Some(ts)) => format!(
                    "更新 {} · 最近调用 {}",
                    format_ts_hm(snap.fetched_at),
                    format_ts_mdhm(ts)
                ),
                _ => format!("更新于 {}", format_ts_hm(snap.fetched_at)),
            };
            (text, StatusTone::Normal)
        } else {
            ("等待刷新".to_string(), StatusTone::Normal)
        };

        let (title, subtitle, left_metric, right_metric) = if let Some(snap) = snap {
            let (left, right) = format_card_metrics(snap, sym);
            (
                format_card_title(entry, snap),
                format_card_subtitle(entry, snap),
                left,
                right,
            )
        } else if is_loading {
            (
                entry.display_name(None),
                format!("连接 {}...", short_host(entry.effective_base_url(&state.config.base_url))),
                "剩 --".to_string(),
                "已用 --".to_string(),
            )
        } else {
            (
                entry.display_name(None),
                mask_api_key(&entry.api_key),
                "剩 --".to_string(),
                "已用 --".to_string(),
            )
        };

        let ring_state = compute_ring_state(
            true,
            snap,
            is_loading,
            is_rate_limited,
            err_msg.is_some() || global_for_this.is_some(),
        );

        out.push(menu_card::KeyCardData {
            key_id: Some(entry.id.clone()),
            is_active,
            is_loading,
            title,
            subtitle,
            left_metric,
            right_metric,
            status,
            status_tone,
            ring_state,
        });
    }
    out
}

#[cfg(not(target_os = "macos"))]
fn rebuild_inline_items_windows(
    menu: &Menu,
    inline_items: &mut Vec<InlineKeyItem>,
    last_sig: &mut String,
    state: &SharedState,
    now: i64,
) {
    let mut sig = String::new();
    let mut entries_rendered: Vec<(String, String, String, bool)> = Vec::new();
    for entry in &state.config.keys {
        let is_active = state.config.active_key_id.as_deref() == Some(entry.id.as_str());
        let kc = state.cache.entry_for(&entry.id);
        let snap = kc.and_then(|c| c.snapshot.as_ref());
        let sym = kc.map(KeyCache::currency_symbol_or_default).unwrap_or("¥");
        let is_loading = state.is_key_loading(&entry.id);
        let is_limited = kc.map(|c| c.rate_limited_until > now).unwrap_or(false);
        let err = state.last_messages.get(&entry.id);

        let top_line = if let Some(s) = snap {
            format!(
                "{} · {} · {}",
                format_card_title(entry, s),
                format_plan_line(s),
                format_quota_line(s, sym)
            )
        } else {
            format!("{} · {}", entry.display_name(None), mask_api_key(&entry.api_key))
        };

        let bar_line = if is_loading {
            "  查询中...".to_string()
        } else if is_limited {
            format!(
                "  限流中 · {} 后恢复",
                format_duration(kc.map(|c| c.rate_limited_until - now).unwrap_or(0))
            )
        } else if let Some(e) = err {
            format!("  {e}")
        } else if let Some(s) = snap {
            format!("  {}", format_text_progress_bar(s))
        } else {
            "  等待刷新".to_string()
        };

        sig.push_str(&format!("{}|{is_active}|{top_line}|{bar_line}\n", entry.id));
        entries_rendered.push((entry.id.clone(), top_line, bar_line, is_active));
    }

    if state.config.keys.is_empty() {
        sig.push_str(&format!("EMPTY|{}\n", state.config.base_url));
    }
    if *last_sig == sig {
        return;
    }
    *last_sig = sig;

    for item in inline_items.drain(..) {
        match item {
            InlineKeyItem::Check(c) => {
                let _ = menu.remove(&c);
            }
            InlineKeyItem::Label(l) => {
                let _ = menu.remove(&l);
            }
        }
    }

    let mut pos = 0usize;
    if entries_rendered.is_empty() {
        let empty = MenuItem::new(
            format!("未添加 API Key（默认 {}）", short_host(&state.config.base_url)),
            false,
            None,
        );
        let _ = menu.insert(&empty, pos);
        inline_items.push(InlineKeyItem::Label(empty));
        return;
    }

    for (id, top_line, bar_line, is_active) in entries_rendered {
        let check = CheckMenuItem::with_id(
            format!("{KEY_ID_SELECT_PREFIX}{id}"),
            top_line,
            true,
            is_active,
            None,
        );
        let _ = menu.insert(&check, pos);
        inline_items.push(InlineKeyItem::Check(check));
        pos += 1;

        let sub = MenuItem::new(bar_line, false, None);
        let _ = menu.insert(&sub, pos);
        inline_items.push(InlineKeyItem::Label(sub));
        pos += 1;
    }
}

fn rebuild_manage_submenu_if_changed(
    submenu: &Submenu,
    last_sig: &mut String,
    state: &SharedState,
) {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut sig = String::new();

    for entry in &state.config.keys {
        let snap = state
            .cache
            .entry_for(&entry.id)
            .and_then(|c| c.snapshot.as_ref());
        let name = entry.display_name(snap);
        let host = short_host(entry.effective_base_url(&state.config.base_url));
        sig.push_str(&format!(
            "{}|{name}|{host}|{}\n",
            entry.id,
            mask_api_key(&entry.api_key)
        ));
        rows.push((entry.id.clone(), name));
    }

    if *last_sig == sig {
        return;
    }
    *last_sig = sig;

    while submenu.remove_at(0).is_some() {}

    if rows.is_empty() {
        let empty = MenuItem::new("暂无 API Key", false, None);
        let _ = submenu.append(&empty);
        return;
    }

    for (id, name) in rows {
        let Some(entry) = state.config.find_key(&id) else {
            continue;
        };
        let sub = Submenu::new(name, true);
        let host = short_host(entry.effective_base_url(&state.config.base_url));
        let info = MenuItem::new(
            format!("{} · {host}", mask_api_key(&entry.api_key)),
            false,
            None,
        );
        let refresh =
            MenuItem::with_id(format!("{KEY_ID_REFRESH_PREFIX}{id}"), "刷新此 Key", true, None);
        let rename =
            MenuItem::with_id(format!("{KEY_ID_RENAME_PREFIX}{id}"), "修改备注名...", true, None);
        let edit_key = MenuItem::with_id(
            format!("{KEY_ID_EDIT_KEY_PREFIX}{id}"),
            "修改 API Key...",
            true,
            None,
        );
        let edit_url = MenuItem::with_id(
            format!("{KEY_ID_EDIT_URL_PREFIX}{id}"),
            "修改服务地址...",
            true,
            None,
        );
        let wallet =
            MenuItem::with_id(format!("{KEY_ID_WALLET_PREFIX}{id}"), "打开钱包页面", true, None);
        let del =
            MenuItem::with_id(format!("{KEY_ID_DELETE_PREFIX}{id}"), "删除此 Key", true, None);
        let sep_info = PredefinedMenuItem::separator();
        let sep_del = PredefinedMenuItem::separator();
        let _ = sub.append_items(&[
            &info,
            &sep_info,
            &refresh,
            &rename,
            &edit_key,
            &edit_url,
            &wallet,
            &sep_del,
            &del,
        ]);
        let _ = submenu.append(&sub);
    }
}

fn short_host(url: &str) -> &str {
    url.trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or(url.trim())
        .trim_end_matches('/')
}

fn format_plan_line(snap: &QuotaSnapshot) -> String {
    match snap.plan_title.as_deref().filter(|s| !s.is_empty()) {
        Some(plan) => plan.to_string(),
        None if snap.unlimited_quota => "无限额度 Key".to_string(),
        None => "固定额度 Key".to_string(),
    }
}

fn format_quota_line(snap: &QuotaSnapshot, sym: &str) -> String {
    match (snap.remain_cny, snap.total_cny) {
        (Some(remain), Some(total)) if total > 0.0 => {
            let pct = snap.used_percent().unwrap_or(0.0).round() as u32;
            format!(
                "剩 {} / {}（已用 {} · {}%）",
                format_money(sym, remain),
                format_money(sym, total),
                format_money(sym, snap.used_cny),
                pct
            )
        }
        (Some(remain), _) => format!(
            "剩 {}（已用 {}）",
            format_money(sym, remain),
            format_money(sym, snap.used_cny)
        ),
        (None, _) => format!("累计已用 {}（无上限）", format_money(sym, snap.used_cny)),
    }
}

#[cfg(any(target_os = "macos", test))]
fn format_card_metrics(snap: &QuotaSnapshot, sym: &str) -> (String, String) {
    match (snap.remain_cny, snap.total_cny) {
        (Some(remain), Some(total)) if total > 0.0 => (
            format!("剩 {}", format_money(sym, remain)),
            format!(
                "已用 {} / {}",
                format_money(sym, snap.used_cny),
                format_money(sym, total)
            ),
        ),
        (Some(remain), _) => (
            format!("剩 {}", format_money(sym, remain)),
            format!("已用 {}", format_money(sym, snap.used_cny)),
        ),
        (None, _) => (
            "无限额度".to_string(),
            format!("累计已用 {}", format_money(sym, snap.used_cny)),
        ),
    }
}

fn format_card_title(entry: &KeyEntry, snap: &QuotaSnapshot) -> String {
    if let Some(user) = snap
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return user.to_string();
    }
    entry.display_name(Some(snap))
}

#[cfg(any(target_os = "macos", test))]
fn format_card_subtitle(entry: &KeyEntry, snap: &QuotaSnapshot) -> String {
    let plan = format_plan_line(snap);
    let custom_label = entry
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let key_name = custom_label.or_else(|| {
        snap.token_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });

    match key_name {
        Some(tok) => format!("{plan} · Key: {tok}"),
        None => plan,
    }
}

fn format_account_line(snap: &QuotaSnapshot) -> String {
    match (
        snap.username.as_deref().filter(|s| !s.is_empty()),
        snap.token_name.as_deref().filter(|s| !s.is_empty()),
    ) {
        (Some(user), Some(tok)) => format!("账号：{user} · Key：{tok}"),
        (Some(user), None) => format!("账号：{user}"),
        (None, Some(tok)) => format!("Key：{tok}"),
        (None, None) => "账号：--".to_string(),
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn format_text_progress_bar(snap: &QuotaSnapshot) -> String {
    match snap.used_percent() {
        Some(pct) => {
            let pct_int = pct.round().clamp(0.0, 999.0) as u32;
            let filled = ((pct / 10.0).round() as usize).min(10);
            let empty = 10 - filled;
            format!(
                "进度：{}{}{} {}%",
                "█".repeat(filled),
                "░".repeat(empty),
                "",
                pct_int
            )
        }
        None => "进度：∞（无上限）".to_string(),
    }
}

fn format_money(sym: &str, amount: f64) -> String {
    let rounded = (amount * 100.0).round() / 100.0;
    if (rounded.fract()).abs() < 1e-6 {
        format!("{sym}{:.0}", rounded)
    } else {
        format!("{sym}{:.2}", rounded)
    }
}

fn format_ts(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|dt: DateTime<Utc>| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| ts.to_string())
}

#[cfg(target_os = "macos")]
fn format_ts_hm(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|dt: DateTime<Utc>| dt.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_else(|| ts.to_string())
}

#[cfg(target_os = "macos")]
fn format_ts_mdhm(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|dt: DateTime<Utc>| dt.with_timezone(&Local).format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| ts.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_money_and_menu_lines() {
        assert_eq!(format_money("¥", 231.0), "¥231");
        assert_eq!(format_money("¥", 94.3155), "¥94.32");
        assert_eq!(format_money("¥", 136.6844), "¥136.68");

        let entry = KeyEntry {
            id: "k1".to_string(),
            label: None,
            api_key: "sk-1234567890abcd".to_string(),
            base_url: None,
        };
        let snap = QuotaSnapshot {
            plan_title: Some("Pro Plan".to_string()),
            subscription_id: Some(1001),
            username: Some("alice".to_string()),
            user_id: Some(100),
            token_name: Some("my-key".to_string()),
            unlimited_quota: true,
            total_cny: Some(231.0),
            used_cny: 136.684492,
            remain_cny: Some(94.315508),
            last_used_at: Some(1797837840),
            fetched_at: 1797912390,
            source: QuotaSource::TokenLog,
        };
        assert_eq!(format_plan_line(&snap), "Pro Plan");
        assert_eq!(
            format_quota_line(&snap, "¥"),
            "剩 ¥94.32 / ¥231（已用 ¥136.68 · 59%）"
        );
        assert_eq!(
            format_card_metrics(&snap, "¥"),
            ("剩 ¥94.32".to_string(), "已用 ¥136.68 / ¥231".to_string())
        );
        assert_eq!(format_card_title(&entry, &snap), "alice");
        assert_eq!(format_card_subtitle(&entry, &snap), "Pro Plan · Key: my-key");
        assert_eq!(format_account_line(&snap), "账号：alice · Key：my-key");
        assert_eq!(format_text_progress_bar(&snap), "进度：██████░░░░ 59%");

        let labeled = KeyEntry {
            label: Some("主力".to_string()),
            ..entry
        };
        assert_eq!(format_card_title(&labeled, &snap), "alice");
        assert_eq!(format_card_subtitle(&labeled, &snap), "Pro Plan · Key: 主力");

        let no_user = QuotaSnapshot {
            username: None,
            plan_title: None,
            unlimited_quota: false,
            ..snap
        };
        assert_eq!(format_card_title(&labeled, &no_user), "主力");
        assert_eq!(
            format_card_subtitle(&labeled, &no_user),
            "固定额度 Key · Key: 主力"
        );
    }

    #[test]
    fn shortens_host_for_display() {
        assert_eq!(short_host("https://token.xjjj.co/"), "token.xjjj.co");
        assert_eq!(short_host("http://localhost:3000"), "localhost:3000");
    }

    #[test]
    fn computes_ring_state_for_loading_and_progress() {
        assert_eq!(
            compute_ring_state(false, None, false, false, false),
            RingState::Empty
        );
        assert_eq!(
            compute_ring_state(true, None, true, false, false),
            RingState::Loading
        );
        assert_eq!(
            compute_ring_state(true, None, false, false, true),
            RingState::Error
        );
    }
}

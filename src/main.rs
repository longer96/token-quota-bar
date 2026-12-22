#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod dialog;
mod icon;
mod menu_card;
mod store;

use api::{fetch_quota, format_duration, FetchOutcome};
use chrono::{DateTime, Local, TimeZone, Utc};
use icon::{build_ring_icon, resize_macos_status_icon, BadgeColor, RingState};
use menu_card::StatusTone;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use store::{
    acquire_single_instance_lock, load_cache, load_config, normalize_base_url, sanitize_api_key,
    save_cache, save_config, AppCache, AppConfig, QuotaSnapshot, QuotaSource,
};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

const ID_REFRESH: &str = "refresh";
const ID_SET_KEY: &str = "set_key";
const ID_SET_URL: &str = "set_url";
const ID_OPEN_WALLET: &str = "open_wallet";
const ID_CLEAR_KEY: &str = "clear_key";
const ID_QUIT: &str = "quit";

#[derive(Debug)]
enum UserEvent {
    MenuClicked(String),
    RefreshFinished {
        generation: u64,
        updated_cache: Box<AppCache>,
        outcome: Box<FetchOutcome>,
    },
    Tick,
    DialogClosed(Option<DialogAction>),
}

#[derive(Debug)]
enum DialogAction {
    ApiKeyUpdated(String),
    BaseUrlUpdated(String),
}

struct SharedState {
    config: AppConfig,
    cache: AppCache,
    generation: u64,
    in_flight_generation: Option<u64>,
    dialog_open: bool,
    last_message: Option<String>,
}

impl SharedState {
    fn is_loading(&self) -> bool {
        self.in_flight_generation == Some(self.generation)
    }

    fn has_api_key(&self) -> bool {
        self.config
            .api_key
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    }

    fn has_base_url(&self) -> bool {
        !self.config.base_url.trim().is_empty()
    }

    fn is_configured(&self) -> bool {
        self.has_api_key() && self.has_base_url()
    }
}

struct MenuHandles {
    #[cfg(target_os = "macos")]
    card: Option<menu_card::MacMenuCard>,
    #[cfg(not(target_os = "macos"))]
    plan: MenuItem,
    #[cfg(not(target_os = "macos"))]
    quota: MenuItem,
    #[cfg(not(target_os = "macos"))]
    progress: MenuItem,
    #[cfg(not(target_os = "macos"))]
    account: MenuItem,
    #[cfg(not(target_os = "macos"))]
    status: MenuItem,
    last_ring: Option<RingState>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--once" || a == "-1") {
        let force = args.iter().any(|a| a == "--force");
        run_once(force);
        return;
    }
    run_tray_app();
}

fn run_once(force: bool) {
    let cfg = load_config();
    let Some(api_key) = cfg.api_key.as_deref().filter(|s| !s.is_empty()) else {
        eprintln!(
            "尚未设置 API Key。请先启动状态栏应用设置，或编辑 {:?}",
            store::config_path()
        );
        std::process::exit(1);
    };
    if cfg.base_url.trim().is_empty() {
        eprintln!(
            "尚未设置服务地址。请先启动状态栏应用设置，或编辑 {:?}",
            store::config_path()
        );
        std::process::exit(1);
    }

    let mut cache = load_cache();
    let outcome = fetch_quota(&cfg, api_key, &mut cache, force);
    let _ = save_cache(&cache);

    let sym = currency_symbol(&cache);

    match outcome {
        FetchOutcome::Updated(s) => print_snapshot(&s, sym, "实时"),
        FetchOutcome::RateLimited(message) => {
            if let Some(s) = cache.snapshot.as_ref() {
                print_snapshot(s, sym, &format!("缓存（{message}）"));
            } else {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
        FetchOutcome::Error(e) => {
            eprintln!("查询失败: {e}");
            std::process::exit(1);
        }
    }
}

fn print_snapshot(s: &QuotaSnapshot, sym: &str, mode: &str) {
    println!("状态: {mode}");
    println!("套餐: {}", format_plan_line(s));
    println!("额度: {}", format_quota_line(s, sym));
    println!("{}", format_account_line(s));
    if let Some(ts) = s.last_used_at {
        println!("最近调用: {}", format_ts(ts));
    }
}

fn run_tray_app() {
    let mut instance_lock = match acquire_single_instance_lock() {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => return, // 已有实例在运行，直接退出避免重复图标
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
    }

    let proxy = event_loop.create_proxy();

    let state = Arc::new(Mutex::new(SharedState {
        config: load_config(),
        cache: load_cache(),
        generation: 0,
        in_flight_generation: None,
        dialog_open: false,
        last_message: None,
    }));

    // 转发菜单事件到主事件循环
    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let _ = menu_proxy.send_event(UserEvent::MenuClicked(event.id.0));
    }));

    // 后台定时唤醒（每 60 秒检查一次是否到达自动刷新周期）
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
                let (tray, mut handles) = create_tray();
                let should_fetch = {
                    let guard = state.lock().expect("state lock");
                    update_tray_ui(&tray, &mut handles, &guard);
                    let now = Utc::now().timestamp();
                    guard.is_configured()
                        && now >= guard.cache.rate_limited_until
                        && (guard.cache.snapshot.is_none()
                            || now >= guard.cache.next_auto_refresh_at)
                };
                tray_holder = Some((tray, handles));

                if should_fetch {
                    spawn_refresh(Arc::clone(&state), proxy.clone(), false);
                    if let Some((tray, handles)) = tray_holder.as_mut() {
                        let guard = state.lock().expect("state lock");
                        update_tray_ui(tray, handles, &guard);
                    }
                }
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::MenuClicked(id) => match id.as_str() {
                    ID_REFRESH => {
                        spawn_refresh(Arc::clone(&state), proxy.clone(), true);
                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            let guard = state.lock().expect("state lock");
                            update_tray_ui(tray, handles, &guard);
                        }
                    }
                    ID_SET_KEY => {
                        let current_key = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.dialog_open {
                                return;
                            }
                            guard.dialog_open = true;
                            guard.config.api_key.clone().unwrap_or_default()
                        };
                        let current_proxy = proxy.clone();
                        thread::spawn(move || {
                            let res = dialog::prompt_input(
                                "设置 API Key",
                                "请输入 Token 平台 API Key（sk-...）：",
                                &current_key,
                            )
                            .map(DialogAction::ApiKeyUpdated);
                            let _ = current_proxy.send_event(UserEvent::DialogClosed(res));
                        });
                    }
                    ID_SET_URL => {
                        let current_url = {
                            let mut guard = state.lock().expect("state lock");
                            if guard.dialog_open {
                                return;
                            }
                            guard.dialog_open = true;
                            if guard.config.base_url.trim().is_empty() {
                                "https://".to_string()
                            } else {
                                guard.config.base_url.clone()
                            }
                        };
                        let current_proxy = proxy.clone();
                        thread::spawn(move || {
                            let res = dialog::prompt_input(
                                "设置服务地址",
                                "请输入 New API 服务地址（如 https://api.example.com）：",
                                &current_url,
                            )
                            .map(DialogAction::BaseUrlUpdated);
                            let _ = current_proxy.send_event(UserEvent::DialogClosed(res));
                        });
                    }
                    ID_OPEN_WALLET => {
                        let base = {
                            let guard = state.lock().expect("state lock");
                            guard.config.base_url.trim().trim_end_matches('/').to_string()
                        };
                        if base.is_empty() {
                            let mut guard = state.lock().expect("state lock");
                            guard.last_message = Some("请先点击「设置服务地址...」".to_string());
                            if let Some((tray, handles)) = tray_holder.as_mut() {
                                update_tray_ui(tray, handles, &guard);
                            }
                        } else {
                            let _ = open::that(format!("{base}/wallet"));
                        }
                    }
                    ID_CLEAR_KEY => {
                        let mut guard = state.lock().expect("state lock");
                        guard.generation += 1;
                        guard.in_flight_generation = None;
                        guard.config.api_key = None;
                        guard.cache.snapshot = None;
                        guard.cache.next_auto_refresh_at = 0;
                        guard.cache.rate_limited_until = 0;
                        guard.last_message = match save_config(&guard.config)
                            .and_then(|_| save_cache(&guard.cache))
                        {
                            Ok(()) => Some("已清除 API Key".to_string()),
                            Err(e) => Some(e),
                        };
                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            update_tray_ui(tray, handles, &guard);
                        }
                    }
                    ID_QUIT => {
                        // Windows 退出前显式释放托盘图标，避免残留幽灵图标
                        tray_holder = None;
                        drop(instance_lock.take());
                        *control_flow = ControlFlow::Exit;
                    }
                    _ => {}
                },
                UserEvent::DialogClosed(action) => {
                    let mut should_refresh = false;
                    let mut prompt_url_next = false;
                    {
                        let mut guard = state.lock().expect("state lock");
                        guard.dialog_open = false;

                        if let Some(action) = action {
                            match action {
                                DialogAction::ApiKeyUpdated(raw_key) => {
                                    match sanitize_api_key(&raw_key) {
                                        Ok(clean_key) => {
                                            let changed =
                                                guard.config.api_key.as_deref() != Some(&clean_key);
                                            if changed {
                                                guard.generation += 1;
                                                guard.in_flight_generation = None;
                                                guard.config.api_key = Some(clean_key);
                                                guard.cache.snapshot = None;
                                                guard.cache.next_auto_refresh_at = 0;
                                                guard.cache.rate_limited_until = 0;
                                            }
                                            guard.last_message = None;
                                            if let Err(e) = save_config(&guard.config)
                                                .and_then(|_| save_cache(&guard.cache))
                                            {
                                                guard.last_message = Some(e);
                                            } else if guard.has_base_url() {
                                                should_refresh = true;
                                            } else {
                                                guard.dialog_open = true;
                                                prompt_url_next = true;
                                            }
                                        }
                                        Err(e) => {
                                            guard.last_message = Some(e);
                                        }
                                    }
                                }
                                DialogAction::BaseUrlUpdated(raw_url) => {
                                    match normalize_base_url(&raw_url) {
                                        Ok(url) => {
                                            let changed = guard.config.base_url != url;
                                            if changed {
                                                guard.generation += 1;
                                                guard.in_flight_generation = None;
                                                guard.config.base_url = url;
                                                guard.cache.snapshot = None;
                                                guard.cache.status_fetched_at = 0;
                                                guard.cache.next_auto_refresh_at = 0;
                                                guard.cache.rate_limited_until = 0;
                                            }
                                            guard.last_message = None;
                                            if let Err(e) = save_config(&guard.config)
                                                .and_then(|_| save_cache(&guard.cache))
                                            {
                                                guard.last_message = Some(e);
                                            } else {
                                                should_refresh = guard.has_api_key();
                                            }
                                        }
                                        Err(err) => {
                                            guard.last_message = Some(err);
                                        }
                                    }
                                }
                            }
                        }

                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            update_tray_ui(tray, handles, &guard);
                        }
                    }

                    if prompt_url_next {
                        let current_proxy = proxy.clone();
                        thread::spawn(move || {
                            let res = dialog::prompt_input(
                                "设置服务地址",
                                "请输入 New API 服务地址（如 https://api.example.com）：",
                                "https://",
                            )
                            .map(DialogAction::BaseUrlUpdated);
                            let _ = current_proxy.send_event(UserEvent::DialogClosed(res));
                        });
                    } else if should_refresh {
                        spawn_refresh(Arc::clone(&state), proxy.clone(), true);
                        if let Some((tray, handles)) = tray_holder.as_mut() {
                            let guard = state.lock().expect("state lock");
                            update_tray_ui(tray, handles, &guard);
                        }
                    }
                }
                UserEvent::RefreshFinished {
                    generation,
                    updated_cache,
                    outcome,
                } => {
                    let mut guard = state.lock().expect("state lock");
                    if generation != guard.generation {
                        return;
                    }
                    guard.in_flight_generation = None;
                    guard.cache = *updated_cache;
                    let save_err = save_cache(&guard.cache).err();

                    match *outcome {
                        FetchOutcome::Updated(_) => {
                            guard.last_message = save_err;
                        }
                        FetchOutcome::RateLimited(message) => {
                            guard.last_message = Some(message);
                        }
                        FetchOutcome::Error(err) => {
                            guard.last_message = Some(err);
                        }
                    }
                    if let Some((tray, handles)) = tray_holder.as_mut() {
                        update_tray_ui(tray, handles, &guard);
                    }
                }
                UserEvent::Tick => {
                    let should_refresh = {
                        let guard = state.lock().expect("state lock");
                        let now = Utc::now().timestamp();
                        let next_due = guard
                            .cache
                            .next_auto_refresh_at
                            .max(guard.cache.rate_limited_until);
                        guard.is_configured() && !guard.is_loading() && now >= next_due
                    };
                    if should_refresh {
                        spawn_refresh(Arc::clone(&state), proxy.clone(), false);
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

fn spawn_refresh(
    state: Arc<Mutex<SharedState>>,
    proxy: EventLoopProxy<UserEvent>,
    is_manual: bool,
) {
    let (generation, cfg_clone, api_key, mut cache_clone) = {
        let mut guard = state.lock().expect("state lock");
        if guard.is_loading() {
            return;
        }
        if !guard.has_base_url() {
            guard.last_message = Some("请先点击「设置服务地址...」".to_string());
            return;
        }
        let Some(key) = guard.config.api_key.clone().filter(|s| !s.is_empty()) else {
            guard.last_message = Some("请先点击「设置 API Key...」".to_string());
            return;
        };
        let gen = guard.generation;
        guard.in_flight_generation = Some(gen);
        (gen, guard.config.clone(), key, guard.cache.clone())
    };

    thread::spawn(move || {
        let outcome = fetch_quota(&cfg_clone, &api_key, &mut cache_clone, is_manual);
        let _ = proxy.send_event(UserEvent::RefreshFinished {
            generation,
            updated_cache: Box::new(cache_clone),
            outcome: Box::new(outcome),
        });
    });
}

fn create_tray() -> (TrayIcon, MenuHandles) {
    let menu = Menu::new();

    #[cfg(not(target_os = "macos"))]
    let (plan, quota, progress, account, status) = {
        let plan = MenuItem::new("未设置 API Key", false, None);
        let quota = MenuItem::new("额度：--", false, None);
        let progress = MenuItem::new("进度：--", false, None);
        let account = MenuItem::new("账号：--", false, None);
        let status = MenuItem::new("请点击下方设置 API Key", false, None);
        let _ = menu.append_items(&[&plan, &quota, &progress, &account, &status]);
        (plan, quota, progress, account, status)
    };

    let sep1 = PredefinedMenuItem::separator();
    let refresh = MenuItem::with_id(ID_REFRESH, "立即刷新", true, None);
    let set_key = MenuItem::with_id(ID_SET_KEY, "设置 API Key...", true, None);
    let set_url = MenuItem::with_id(ID_SET_URL, "设置服务地址...", true, None);
    let open_wallet = MenuItem::with_id(ID_OPEN_WALLET, "打开钱包页面", true, None);
    let clear_key = MenuItem::with_id(ID_CLEAR_KEY, "清除 API Key", true, None);
    let sep2 = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id(ID_QUIT, "退出", true, None);

    let _ = menu.append_items(&[
        &sep1,
        &refresh,
        &set_key,
        &set_url,
        &open_wallet,
        &clear_key,
        &sep2,
        &quit,
    ]);

    #[cfg(target_os = "macos")]
    let card = menu_card::MacMenuCard::attach_to_menu(&menu);

    let icon = build_ring_icon(RingState::Empty);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Token 额度")
        .with_icon(icon)
        .build()
        .expect("failed to build tray icon");

    resize_macos_status_icon(21.5);

    (
        tray,
        MenuHandles {
            #[cfg(target_os = "macos")]
            card,
            #[cfg(not(target_os = "macos"))]
            plan,
            #[cfg(not(target_os = "macos"))]
            quota,
            #[cfg(not(target_os = "macos"))]
            progress,
            #[cfg(not(target_os = "macos"))]
            account,
            #[cfg(not(target_os = "macos"))]
            status,
            last_ring: Some(RingState::Empty),
        },
    )
}

fn update_tray_ui(tray: &TrayIcon, handles: &mut MenuHandles, state: &SharedState) {
    let sym = currency_symbol(&state.cache);
    let has_key = state.has_api_key();
    let has_url = state.has_base_url();
    let configured = has_key && has_url;
    let now = Utc::now().timestamp();
    let is_rate_limited = state.cache.rate_limited_until > now;

    let badge = if is_rate_limited {
        Some(BadgeColor::Warning)
    } else if state.last_message.is_some() {
        Some(BadgeColor::Error)
    } else {
        None
    };

    let ring_state = if !configured {
        RingState::Empty
    } else if let Some(snap) = state.cache.snapshot.as_ref() {
        match snap.used_percent() {
            Some(pct) => RingState::Progress {
                used_pct: pct.round().clamp(0.0, 999.0) as u16,
                badge,
            },
            None => RingState::Unlimited { badge },
        }
    } else if state.is_loading() {
        RingState::Loading
    } else {
        RingState::Error
    };

    if handles.last_ring != Some(ring_state) {
        let _ = tray.set_icon(Some(build_ring_icon(ring_state)));
        resize_macos_status_icon(21.5);
        handles.last_ring = Some(ring_state);
    }

    let tooltip = if !has_key {
        "Token 额度：未设置 API Key".to_string()
    } else if !has_url {
        "Token 额度：未设置服务地址".to_string()
    } else if let Some(snap) = state.cache.snapshot.as_ref() {
        format!("{} · {}", format_plan_line(snap), format_quota_line(snap, sym))
    } else if state.is_loading() {
        "Token 额度：查询中...".to_string()
    } else {
        "Token 额度：暂不可用".to_string()
    };

    #[cfg(target_os = "macos")]
    tray.set_title(None::<&str>);

    let _ = tray.set_tooltip(Some(&tooltip));

    let (status_text, status_tone) = if state.is_loading() {
        ("查询中...".to_string(), StatusTone::Normal)
    } else if is_rate_limited {
        let rem = state.cache.rate_limited_until - now;
        (
            format!(
                "限流中 · {} 后恢复（{}）",
                format_duration(rem),
                format_ts_hm(state.cache.rate_limited_until)
            ),
            StatusTone::Warning,
        )
    } else if let Some(msg) = state.last_message.as_deref() {
        (msg.to_string(), StatusTone::Error)
    } else if let Some(snap) = state.cache.snapshot.as_ref() {
        let text = match (snap.source, snap.last_used_at) {
            (QuotaSource::TokenLog, Some(ts)) => format!(
                "更新 {} · 最近调用 {}",
                format_ts_hm(snap.fetched_at),
                format_ts_mdhm(ts)
            ),
            _ => format!("更新于 {}", format_ts_hm(snap.fetched_at)),
        };
        (text, StatusTone::Normal)
    } else if !has_key {
        ("请点击下方「设置 API Key...」".to_string(), StatusTone::Normal)
    } else if !has_url {
        ("请点击下方「设置服务地址...」".to_string(), StatusTone::Normal)
    } else {
        ("就绪".to_string(), StatusTone::Normal)
    };

    #[cfg(target_os = "macos")]
    {
        if let Some(card) = handles.card.as_mut() {
            let (title, subtitle, left_metric, right_metric) =
                if let Some(snap) = state.cache.snapshot.as_ref() {
                    let (left, right) = format_card_metrics(snap, sym);
                    (
                        format_plan_line(snap),
                        format_account_subtitle(snap),
                        left,
                        right,
                    )
                } else if !has_key {
                    (
                        "未设置 API Key".to_string(),
                        "点击下方输入后即可查看".to_string(),
                        "剩 --".to_string(),
                        "已用 --".to_string(),
                    )
                } else if !has_url {
                    (
                        "未设置服务地址".to_string(),
                        "点击下方输入 New API 地址".to_string(),
                        "剩 --".to_string(),
                        "已用 --".to_string(),
                    )
                } else if state.is_loading() {
                    (
                        "正在查询额度".to_string(),
                        "连接中...".to_string(),
                        "剩 --".to_string(),
                        "已用 --".to_string(),
                    )
                } else {
                    (
                        "暂无额度数据".to_string(),
                        "请稍后点击立即刷新".to_string(),
                        "剩 --".to_string(),
                        "已用 --".to_string(),
                    )
                };

            card.update(&menu_card::CardData {
                title: &title,
                subtitle: &subtitle,
                left_metric: &left_metric,
                right_metric: &right_metric,
                status: &status_text,
                status_tone,
                ring_state,
            });
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = status_tone;
        if let Some(snap) = state.cache.snapshot.as_ref() {
            handles.plan.set_text(format_plan_line(snap));
            handles.quota.set_text(format_quota_line(snap, sym));
            handles.progress.set_text(format_text_progress_bar(snap));
            handles.account.set_text(format_account_line(snap));
        } else if !has_key {
            handles.plan.set_text("未设置 API Key");
            handles.quota.set_text("额度：--");
            handles.progress.set_text("进度：--");
            handles.account.set_text("账号：--");
        } else if !has_url {
            handles.plan.set_text("未设置服务地址");
            handles.quota.set_text("额度：--");
            handles.progress.set_text("进度：--");
            handles.account.set_text("账号：--");
        } else if state.is_loading() {
            handles.plan.set_text("正在查询额度...");
            handles.quota.set_text("额度：--");
            handles.progress.set_text("进度：...");
            handles.account.set_text("账号：--");
        } else {
            handles.plan.set_text("暂无额度数据");
            handles.quota.set_text("额度：--");
            handles.progress.set_text("进度：--");
            handles.account.set_text("账号：--");
        }
        handles.status.set_text(status_text);
    }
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

#[cfg(any(target_os = "macos", test))]
fn format_account_subtitle(snap: &QuotaSnapshot) -> String {
    match (
        snap.username.as_deref().filter(|s| !s.is_empty()),
        snap.token_name.as_deref().filter(|s| !s.is_empty()),
    ) {
        (Some(user), Some(tok)) => format!("{user} · Key: {tok}"),
        (Some(user), None) => user.to_string(),
        (None, Some(tok)) => format!("Key: {tok}"),
        (None, None) => "已连接".to_string(),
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
            format!("进度：{}{}{} {}%", "█".repeat(filled), "░".repeat(empty), "", pct_int)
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

fn currency_symbol(cache: &AppCache) -> &str {
    if cache.currency_symbol.is_empty() {
        "¥"
    } else {
        cache.currency_symbol.as_str()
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

fn format_ts_hm(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|dt: DateTime<Utc>| dt.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_else(|| ts.to_string())
}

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
        assert_eq!(format_account_subtitle(&snap), "alice · Key: my-key");
        assert_eq!(format_account_line(&snap), "账号：alice · Key：my-key");
        assert_eq!(format_text_progress_bar(&snap), "进度：██████░░░░ 59%");
    }
}

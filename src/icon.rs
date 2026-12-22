use std::f32::consts::TAU;
use tray_icon::Icon;

pub const TRAY_ICON_SIZE: u32 = 64;
#[cfg(target_os = "macos")]
pub const CARD_RING_SIZE: u32 = 128;
#[cfg(target_os = "macos")]
pub const CARD_BAR_WIDTH: u32 = 448;
#[cfg(target_os = "macos")]
pub const CARD_BAR_HEIGHT: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingState {
    /// 未配置 API Key：空心灰环 + "-"
    Empty,
    /// 首次加载中：蓝色弧段 + "..."
    Loading,
    /// 正常额度使用进度：used_pct 为整数使用百分比 (0..=999)，badge 为异常提示
    Progress {
        used_pct: u16,
        badge: Option<BadgeColor>,
    },
    /// 无限额度且无套餐总额（仅知道已用量）：蓝色满环 + "∞"
    Unlimited { badge: Option<BadgeColor> },
    /// 无缓存且出错：灰环 + 红色 "!"
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeColor {
    Warning,
    Error,
}

/// 生成 64x64 抗锯齿圆形进度环图标（顶部状态栏 / Windows 托盘用）。
pub fn build_ring_icon(state: RingState) -> Icon {
    let rgba = render_ring_rgba(state, TRAY_ICON_SIZE, true);
    Icon::from_rgba(rgba, TRAY_ICON_SIZE, TRAY_ICON_SIZE).expect("valid ring icon RGBA")
}

/// 生成任意正方形尺寸的抗锯齿圆形进度环 RGBA（参考 Apple AirPods 连接弹窗圆环风格）。
/// `with_inner_backdrop`: 顶部状态栏传 true（浅色壁纸下也能看清白字），深色卡片内传 false。
pub fn render_ring_rgba(state: RingState, size: u32, with_inner_backdrop: bool) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);

    let s = size as f32 / 64.0;
    let center = (size as f32 - 1.0) / 2.0;
    let radius = 27.3 * s;
    let half_stroke = 4.15 * s;
    let inner_fill_radius = radius - half_stroke + 0.6 * s;
    let aa = 0.9 * s.max(1.0);

    // 更清晰的未使用背景轨道（参考 AirPods 弹窗中的中深灰轨道）
    let track_color: [f32; 4] = [152.0 / 255.0, 156.0 / 255.0, 166.0 / 255.0, 0.56];
    // 顶部状态栏浅色模式兜底暗底；深色菜单栏上自然融为一体
    let inner_bg_color: [f32; 4] = [20.0 / 255.0, 22.0 / 255.0, 28.0 / 255.0, 0.46];

    let (arc_ratio, arc_start_rgb, arc_end_rgb, text_rgb, label, badge) = match state {
        RingState::Empty => (
            0.0,
            [0.0; 3],
            [0.0; 3],
            [235.0 / 255.0, 237.0 / 255.0, 242.0 / 255.0],
            CenterLabel::Dash,
            None,
        ),
        RingState::Loading => (
            0.30,
            [10.0 / 255.0, 132.0 / 255.0, 1.0],
            [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0],
            [1.0, 1.0, 1.0],
            CenterLabel::Dots,
            None,
        ),
        RingState::Progress { used_pct, badge } => {
            let ratio = (used_pct as f32 / 100.0).clamp(0.0, 1.0);
            let (c1, c2) = progress_palette(ratio);
            (
                ratio,
                c1,
                c2,
                [248.0 / 255.0, 249.0 / 255.0, 252.0 / 255.0],
                CenterLabel::Number(used_pct),
                badge,
            )
        }
        RingState::Unlimited { badge } => (
            1.0,
            [10.0 / 255.0, 132.0 / 255.0, 1.0],
            [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0],
            [248.0 / 255.0, 249.0 / 255.0, 252.0 / 255.0],
            CenterLabel::Infinity,
            badge,
        ),
        RingState::Error => (
            0.0,
            [0.0; 3],
            [0.0; 3],
            [1.0, 92.0 / 255.0, 92.0 / 255.0],
            CenterLabel::Bang,
            None,
        ),
    };

    let final_text_rgb = match badge {
        Some(BadgeColor::Warning) => [253.0 / 255.0, 224.0 / 255.0, 71.0 / 255.0],
        Some(BadgeColor::Error) => [1.0, 105.0 / 255.0, 97.0 / 255.0],
        None => text_rgb,
    };

    let sweep = arc_ratio * TAU;
    let start_cap = (center, center - radius);
    let end_cap = (center + radius * sweep.sin(), center - radius * sweep.cos());

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let dx = fx - center;
            let dy = fy - center;
            let dist = dx.hypot(dy);

            // 0. 可选圆内柔和暗底
            let mut out = if with_inner_backdrop {
                let inner_cov = smooth_cov(dist - inner_fill_radius, aa);
                [
                    inner_bg_color[0],
                    inner_bg_color[1],
                    inner_bg_color[2],
                    inner_bg_color[3] * inner_cov,
                ]
            } else {
                [0.0; 4]
            };

            // 1. 底层未使用进度轨道
            let track_sdf = (dist - radius).abs() - half_stroke;
            let track_cov = smooth_cov(track_sdf, aa);
            if track_cov > 0.0 {
                out = blend_over(
                    out,
                    [
                        track_color[0],
                        track_color[1],
                        track_color[2],
                        track_color[3] * track_cov,
                    ],
                );
            }

            // 2. 前景圆角进度弧（从 12 点钟顺时针绘制）
            if arc_ratio > 0.005 {
                let angle = dx.atan2(-dy).rem_euclid(TAU);
                let (arc_sdf, t) = if arc_ratio >= 0.999 {
                    (
                        (dist - radius).abs() - half_stroke,
                        0.5 - 0.5 * angle.cos(),
                    )
                } else if angle <= sweep {
                    (
                        (dist - radius).abs() - half_stroke,
                        (angle / sweep).clamp(0.0, 1.0),
                    )
                } else {
                    let d_start = (fx - start_cap.0).hypot(fy - start_cap.1);
                    let d_end = (fx - end_cap.0).hypot(fy - end_cap.1);
                    let cap_t = if d_start <= d_end { 0.0 } else { 1.0 };
                    (d_start.min(d_end) - half_stroke, cap_t)
                };

                let arc_cov = smooth_cov(arc_sdf, aa);
                if arc_cov > 0.0 {
                    let fg = [
                        lerp(arc_start_rgb[0], arc_end_rgb[0], t),
                        lerp(arc_start_rgb[1], arc_end_rgb[1], t),
                        lerp(arc_start_rgb[2], arc_end_rgb[2], t),
                        arc_cov,
                    ];
                    out = blend_over(out, fg);
                }
            }

            // 3. 圆圈中心的抗锯齿白色数字/符号
            let glyph_sdf = eval_center_label_sdf(label, fx / s, fy / s, center / s) * s;
            let glyph_cov = smooth_cov(glyph_sdf, 0.85 * s.max(1.0));
            if glyph_cov > 0.0 {
                let fg = [
                    final_text_rgb[0],
                    final_text_rgb[1],
                    final_text_rgb[2],
                    glyph_cov,
                ];
                out = blend_over(out, fg);
            }

            rgba.push((out[0].clamp(0.0, 1.0) * 255.0).round() as u8);
            rgba.push((out[1].clamp(0.0, 1.0) * 255.0).round() as u8);
            rgba.push((out[2].clamp(0.0, 1.0) * 255.0).round() as u8);
            rgba.push((out[3].clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }

    rgba
}

/// 渲染菜单卡片中的圆角水平进度条（448x10 Retina）。
#[cfg(any(target_os = "macos", test))]
pub fn render_progress_bar_rgba(state: RingState, width: u32, height: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let w = width as f32;
    let h = height as f32;
    let r = (h - 1.0) / 2.0;
    let cy = (h - 1.0) / 2.0;
    let aa = 0.9_f32;

    let track_color: [f32; 4] = [152.0 / 255.0, 156.0 / 255.0, 166.0 / 255.0, 0.42];
    let (ratio, c1, c2) = match state {
        RingState::Progress { used_pct, .. } => {
            let ratio = (used_pct as f32 / 100.0).clamp(0.0, 1.0);
            let (s, e) = progress_palette(ratio);
            (ratio, s, e)
        }
        RingState::Unlimited { .. } => (
            1.0,
            [10.0 / 255.0, 132.0 / 255.0, 1.0],
            [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0],
        ),
        RingState::Loading => (
            0.30,
            [10.0 / 255.0, 132.0 / 255.0, 1.0],
            [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0],
        ),
        RingState::Empty | RingState::Error => (0.0, [0.0; 3], [0.0; 3]),
    };

    let fill_end_x = (r + (w - 1.0 - 2.0 * r) * ratio).clamp(r, w - 1.0 - r);

    for y in 0..height {
        for x in 0..width {
            let p = (x as f32, y as f32);
            let track_sdf = sd_segment(p, (r, cy), (w - 1.0 - r, cy)) - r;
            let track_cov = smooth_cov(track_sdf, aa);
            let mut out = [
                track_color[0],
                track_color[1],
                track_color[2],
                track_color[3] * track_cov,
            ];

            if ratio > 0.005 {
                let fill_sdf = sd_segment(p, (r, cy), (fill_end_x, cy)) - r;
                let fill_cov = smooth_cov(fill_sdf, aa).min(track_cov);
                if fill_cov > 0.0 {
                    let t = (p.0 / w).clamp(0.0, 1.0);
                    let fg = [
                        lerp(c1[0], c2[0], t),
                        lerp(c1[1], c2[1], t),
                        lerp(c1[2], c2[2], t),
                        fill_cov,
                    ];
                    out = blend_over(out, fg);
                }
            }

            rgba.push((out[0].clamp(0.0, 1.0) * 255.0).round() as u8);
            rgba.push((out[1].clamp(0.0, 1.0) * 255.0).round() as u8);
            rgba.push((out[2].clamp(0.0, 1.0) * 255.0).round() as u8);
            rgba.push((out[3].clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }

    rgba
}

#[derive(Debug, Clone, Copy)]
enum CenterLabel {
    Number(u16),
    Dash,
    Dots,
    Infinity,
    Bang,
}

/// Apple 系统高饱和语义色（参考 AirPods 弹窗绿色 #30D158）。
fn progress_palette(used_ratio: f32) -> ([f32; 3], [f32; 3]) {
    if used_ratio < 0.65 {
        // 充足（已用 < 65%）：Apple 亮绿
        (
            [48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0],
            [62.0 / 255.0, 224.0 / 255.0, 108.0 / 255.0],
        )
    } else if used_ratio < 0.85 {
        // 偏高（已用 65%..85%）：Apple 暖橙
        (
            [1.0, 159.0 / 255.0, 10.0 / 255.0],
            [1.0, 184.0 / 255.0, 48.0 / 255.0],
        )
    } else {
        // 告急（已用 >= 85%）：Apple 珊瑚红
        (
            [1.0, 69.0 / 255.0, 58.0 / 255.0],
            [1.0, 102.0 / 255.0, 92.0 / 255.0],
        )
    }
}

fn eval_center_label_sdf(label: CenterLabel, x: f32, y: f32, center: f32) -> f32 {
    match label {
        CenterLabel::Dash => {
            sd_segment((x, y), (center - 7.5, center), (center + 7.5, center)) - 2.5
        }
        CenterLabel::Dots => {
            let d1 = (x - (center - 8.5)).hypot(y - center) - 2.4;
            let d2 = (x - center).hypot(y - center) - 2.4;
            let d3 = (x - (center + 8.5)).hypot(y - center) - 2.4;
            d1.min(d2).min(d3)
        }
        CenterLabel::Infinity => {
            let r = 5.4;
            let d1 = ((x - (center - r)).hypot(y - center) - r).abs() - 2.25;
            let d2 = ((x - (center + r)).hypot(y - center) - r).abs() - 2.25;
            d1.min(d2)
        }
        CenterLabel::Bang => {
            let stem = sd_segment((x, y), (center, center - 10.5), (center, center + 3.0)) - 2.6;
            let dot = (x - center).hypot(y - (center + 9.2)) - 2.7;
            stem.min(dot)
        }
        CenterLabel::Number(val) => {
            let capped = val.min(100);
            if capped < 10 {
                let scale = 1.24;
                let w = 12.0 * scale;
                let h = 22.0 * scale;
                let ox = center - w / 2.0;
                let oy = center - h / 2.0;
                digit_sdf(capped as u8, (x - ox) / scale, (y - oy) / scale) * scale - 2.45
            } else if capped < 100 {
                let d0 = (capped / 10) as u8;
                let d1 = (capped % 10) as u8;
                let scale = 1.12;
                let w = 12.0 * scale;
                let h = 22.0 * scale;
                let gap = 2.8;
                let total_w = w * 2.0 + gap;
                let ox0 = center - total_w / 2.0;
                let ox1 = ox0 + w + gap;
                let oy = center - h / 2.0;
                let s0 = digit_sdf(d0, (x - ox0) / scale, (y - oy) / scale) * scale;
                let s1 = digit_sdf(d1, (x - ox1) / scale, (y - oy) / scale) * scale;
                s0.min(s1) - 2.25
            } else {
                // 100：紧凑三位数排版，确保完整落在圆环内
                let scale = 0.78;
                let h = 22.0 * scale;
                let w1 = 7.5 * scale;
                let w0 = 12.0 * scale;
                let gap = 2.0;
                let total_w = w1 + w0 * 2.0 + gap * 2.0;
                let ox0 = center - total_w / 2.0 - 2.2 * scale;
                let ox1 = center - total_w / 2.0 + w1 + gap;
                let ox2 = ox1 + w0 + gap;
                let oy = center - h / 2.0;
                let s0 = digit_sdf(1, (x - ox0) / scale, (y - oy) / scale) * scale;
                let s1 = digit_sdf(0, (x - ox1) / scale, (y - oy) / scale) * scale;
                let s2 = digit_sdf(0, (x - ox2) / scale, (y - oy) / scale) * scale;
                s0.min(s1).min(s2) - 1.8
            }
        }
    }
}

/// 在 12x22 规范化坐标系内返回数字中轴线的无符号距离（外部再减去笔画半宽）。
fn digit_sdf(digit: u8, x: f32, y: f32) -> f32 {
    let p = (x, y);
    match digit {
        0 => (sd_segment(p, (6.0, 6.5), (6.0, 15.5)) - 4.4).abs(),
        1 => {
            let stem = sd_segment(p, (6.5, 2.2), (6.5, 19.8));
            let hook = sd_segment(p, (3.0, 5.4), (6.5, 2.2));
            stem.min(hook)
        }
        2 => {
            let top = sd_arc(p, (6.0, 6.7), 4.4, 195.0, 35.0);
            let diag = sd_segment(p, (9.6, 9.2), (1.8, 19.8));
            let base = sd_segment(p, (1.8, 19.8), (10.4, 19.8));
            top.min(diag).min(base)
        }
        3 => {
            let top = sd_arc(p, (5.8, 6.5), 4.2, 200.0, 90.0);
            let bot = sd_arc(p, (5.8, 15.3), 4.5, 270.0, 160.0);
            top.min(bot)
        }
        4 => {
            let diag = sd_segment(p, (7.8, 2.2), (1.4, 14.2));
            let bar = sd_segment(p, (1.4, 14.2), (10.6, 14.2));
            let stem = sd_segment(p, (7.8, 2.2), (7.8, 19.8));
            diag.min(bar).min(stem)
        }
        5 => {
            let top = sd_segment(p, (2.4, 2.2), (9.8, 2.2));
            let left = sd_segment(p, (2.4, 2.2), (2.0, 10.2));
            let bridge = sd_segment(p, (2.0, 10.2), (5.8, 10.0));
            let belly = sd_arc(p, (5.8, 14.9), 4.9, 270.0, 160.0);
            top.min(left).min(bridge).min(belly)
        }
        6 => digit_six_sdf(x, y),
        7 => {
            let top = sd_segment(p, (1.6, 2.2), (10.4, 2.2));
            let diag = sd_segment(p, (10.4, 2.2), (4.4, 19.8));
            top.min(diag)
        }
        8 => {
            let top = ((x - 6.0).hypot(y - 6.5) - 4.1).abs();
            let bot = ((x - 6.0).hypot(y - 15.2) - 4.6).abs();
            top.min(bot)
        }
        9 => digit_six_sdf(12.0 - x, 22.0 - y),
        _ => 1e6,
    }
}

fn digit_six_sdf(x: f32, y: f32) -> f32 {
    let p = (x, y);
    let bowl = ((x - 6.0).hypot(y - 15.0) - 4.7).abs();
    let stem1 = sd_segment(p, (7.8, 2.2), (2.8, 9.0));
    let stem2 = sd_segment(p, (2.8, 9.0), (1.3, 15.0));
    bowl.min(stem1).min(stem2)
}

fn sd_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let pax = p.0 - a.0;
    let pay = p.1 - a.1;
    let bax = b.0 - a.0;
    let bay = b.1 - a.1;
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-6 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pax - bax * h).hypot(pay - bay * h)
}

/// 顺时针圆弧 SDF（屏幕坐标系：0°=右，90°=下，180°=左，270°=上）。
fn sd_arc(p: (f32, f32), c: (f32, f32), r: f32, start_deg: f32, end_deg: f32) -> f32 {
    let start = start_deg.to_radians().rem_euclid(TAU);
    let end = end_deg.to_radians().rem_euclid(TAU);
    let sweep = (end - start).rem_euclid(TAU);

    let dx = p.0 - c.0;
    let dy = p.1 - c.1;
    let ang = dy.atan2(dx).rem_euclid(TAU);
    let rel = (ang - start).rem_euclid(TAU);

    if rel <= sweep {
        (dx.hypot(dy) - r).abs()
    } else {
        let sx = c.0 + r * start.cos();
        let sy = c.1 + r * start.sin();
        let ex = c.0 + r * end.cos();
        let ey = c.1 + r * end.sin();
        (p.0 - sx).hypot(p.1 - sy).min((p.0 - ex).hypot(p.1 - ey))
    }
}

fn smooth_cov(sdf: f32, aa: f32) -> f32 {
    let t = ((aa - sdf) / (2.0 * aa)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 标准 Porter-Duff src-over 混合（直通 alpha 输入输出，无暗边伪影）。
fn blend_over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let sa = src[3];
    let da = dst[3];
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        return [0.0; 4];
    }
    let mix = |sc: f32, dc: f32| (sc * sa + dc * da * (1.0 - sa)) / out_a;
    [
        mix(src[0], dst[0]),
        mix(src[1], dst[1]),
        mix(src[2], dst[2]),
        out_a,
    ]
}

/// macOS 下 tray-icon 默认将图标压到 18pt；此处放大到 21.5pt（贴合 22pt 菜单栏），更清晰大气。
#[cfg(target_os = "macos")]
pub fn resize_macos_status_icon(size_pt: f64) {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSApplication, NSStatusBarButton, NSView};
    use objc2_foundation::{MainThreadMarker, NSSize};

    fn update_view_tree(view: &NSView, size_pt: f64) {
        if let Some(button) = view.downcast_ref::<NSStatusBarButton>() {
            if let Some(img) = button.image() {
                img.setSize(NSSize::new(size_pt, size_pt));
                button.setImage(Some(&img));
                let bounds = button.bounds();
                for sub in button.subviews() {
                    sub.setFrame(bounds);
                }
            }
            return;
        }
        for sub in view.subviews() {
            update_view_tree(&sub, size_pt);
        }
    }

    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let windows = app.windows();
        for win in windows {
            let content: Option<Retained<NSView>> = win.contentView();
            if let Some(view) = content {
                update_view_tree(&view, size_pt);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn resize_macos_status_icon(_size_pt: f64) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_ring_and_progress_bar_for_all_states() {
        for state in [
            RingState::Empty,
            RingState::Loading,
            RingState::Progress {
                used_pct: 0,
                badge: None,
            },
            RingState::Progress {
                used_pct: 7,
                badge: None,
            },
            RingState::Progress {
                used_pct: 59,
                badge: None,
            },
            RingState::Progress {
                used_pct: 78,
                badge: Some(BadgeColor::Warning),
            },
            RingState::Progress {
                used_pct: 92,
                badge: Some(BadgeColor::Error),
            },
            RingState::Progress {
                used_pct: 100,
                badge: None,
            },
            RingState::Unlimited { badge: None },
            RingState::Error,
        ] {
            let rgba = render_ring_rgba(state, TRAY_ICON_SIZE, true);
            assert_eq!(rgba.len(), (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize);
            assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0));

            let bar = render_progress_bar_rgba(state, 200, 10);
            assert_eq!(bar.len(), 200 * 10 * 4);
            assert!(bar.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
        }
    }
}

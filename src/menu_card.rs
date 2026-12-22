#[cfg(target_os = "macos")]
use crate::icon::RingState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Normal,
    Warning,
    Error,
}

#[cfg(target_os = "macos")]
pub struct CardData<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub left_metric: &'a str,
    pub right_metric: &'a str,
    pub status: &'a str,
    pub status_tone: StatusTone,
    pub ring_state: RingState,
}

#[cfg(target_os = "macos")]
pub struct MacMenuCard {
    title_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    subtitle_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    left_metric_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    right_metric_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    status_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    ring_view: objc2::rc::Retained<objc2_app_kit::NSImageView>,
    bar_view: objc2::rc::Retained<objc2_app_kit::NSImageView>,
    last_ring: Option<RingState>,
}

#[cfg(target_os = "macos")]
impl MacMenuCard {
    /// 在 NSMenu 顶部插入一张参考 macOS AirPods 弹窗风格的原生卡片（含大圆环进度 + 水平进度条）。
    pub fn attach_to_menu(menu: &tray_icon::menu::Menu) -> Option<Self> {
        use crate::icon::{
            render_progress_bar_rgba, render_ring_rgba, CARD_BAR_HEIGHT, CARD_BAR_WIDTH,
            CARD_RING_SIZE,
        };
        use objc2_app_kit::{
            NSBox, NSBoxType, NSColor, NSFont, NSFontWeightMedium, NSFontWeightRegular,
            NSFontWeightSemibold, NSImageScaling, NSImageView, NSLineBreakMode, NSMenu, NSMenuItem,
            NSTextAlignment, NSTextField, NSTitlePosition, NSView,
        };
        use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
        use tray_icon::menu::ContextMenu;

        let mtm = MainThreadMarker::new()?;
        let ns_menu_ptr = menu.ns_menu().cast::<NSMenu>();
        if ns_menu_ptr.is_null() {
            return None;
        }
        let ns_menu = unsafe { &*ns_menu_ptr };

        let root_w = 276.0;
        let root_h = 118.0;
        let root = NSView::initWithFrame(
            mtm.alloc::<NSView>(),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(root_w, root_h)),
        );

        // 圆角深色卡片容器（接近 AirPods 悬浮条的圆角质感与细腻描边）
        let card_x = 10.0;
        let card_y = 6.0;
        let card_w = root_w - 20.0;
        let card_h = root_h - 10.0;
        let card = NSBox::initWithFrame(
            mtm.alloc::<NSBox>(),
            NSRect::new(NSPoint::new(card_x, card_y), NSSize::new(card_w, card_h)),
        );
        card.setBoxType(NSBoxType::Custom);
        card.setTitlePosition(NSTitlePosition::NoTitle);
        card.setCornerRadius(14.0);
        card.setBorderWidth(0.75);
        card.setContentViewMargins(NSSize::new(0.0, 0.0));
        let card_fill = NSColor::colorWithSRGBRed_green_blue_alpha(0.13, 0.14, 0.17, 0.90);
        let card_border = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.12);
        card.setFillColor(&card_fill);
        card.setBorderColor(&card_border);

        let primary_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.97, 0.98, 1.0, 1.0);
        let secondary_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.70, 0.73, 0.79, 1.0);
        let tertiary_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.56, 0.59, 0.66, 1.0);

        let make_label = |frame: NSRect,
                          font: &NSFont,
                          color: &NSColor,
                          align: NSTextAlignment|
         -> objc2::rc::Retained<NSTextField> {
            let lbl = NSTextField::labelWithString(&NSString::from_str(""), mtm);
            lbl.setFrame(frame);
            lbl.setFont(Some(font));
            lbl.setTextColor(Some(color));
            lbl.setAlignment(align);
            lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            lbl
        };

        let title_font = NSFont::boldSystemFontOfSize(14.5);
        let subtitle_font =
            NSFont::systemFontOfSize_weight(11.5, unsafe { NSFontWeightRegular });
        let metric_left_font =
            NSFont::monospacedDigitSystemFontOfSize_weight(12.0, unsafe { NSFontWeightSemibold });
        let metric_right_font =
            NSFont::monospacedDigitSystemFontOfSize_weight(11.0, unsafe { NSFontWeightMedium });
        let status_font =
            NSFont::systemFontOfSize_weight(10.0, unsafe { NSFontWeightRegular });

        // 顶部左侧：套餐名 + 账号/Key 副标题
        let title_label = make_label(
            NSRect::new(NSPoint::new(14.0, 76.0), NSSize::new(172.0, 20.0)),
            &title_font,
            &primary_color,
            NSTextAlignment::Left,
        );
        let subtitle_label = make_label(
            NSRect::new(NSPoint::new(14.0, 56.0), NSSize::new(172.0, 16.0)),
            &subtitle_font,
            &secondary_color,
            NSTextAlignment::Left,
        );

        // 顶部右侧：大号 46x46pt 圆形进度环（与 AirPods 弹窗右侧电量环一致）
        let init_ring_rgba = render_ring_rgba(RingState::Empty, CARD_RING_SIZE, false);
        let init_ring_img = rgba_to_nsimage(&init_ring_rgba, CARD_RING_SIZE, CARD_RING_SIZE, 46.0, 46.0)?;
        let ring_view = NSImageView::imageViewWithImage(&init_ring_img, mtm);
        ring_view.setFrame(NSRect::new(
            NSPoint::new(card_w - 14.0 - 46.0, 53.0),
            NSSize::new(46.0, 46.0),
        ));
        ring_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);

        // 中间：剩余额度（左）+ 已用/总额（右）
        let left_metric_label = make_label(
            NSRect::new(NSPoint::new(14.0, 32.0), NSSize::new(104.0, 16.0)),
            &metric_left_font,
            &primary_color,
            NSTextAlignment::Left,
        );
        let right_metric_label = make_label(
            NSRect::new(NSPoint::new(118.0, 32.0), NSSize::new(124.0, 16.0)),
            &metric_right_font,
            &secondary_color,
            NSTextAlignment::Right,
        );

        // 中下：圆角水平进度条
        let bar_w = card_w - 28.0;
        let init_bar_rgba = render_progress_bar_rgba(RingState::Empty, CARD_BAR_WIDTH, CARD_BAR_HEIGHT);
        let init_bar_img = rgba_to_nsimage(&init_bar_rgba, CARD_BAR_WIDTH, CARD_BAR_HEIGHT, bar_w, 5.0)?;
        let bar_view = NSImageView::imageViewWithImage(&init_bar_img, mtm);
        bar_view.setFrame(NSRect::new(
            NSPoint::new(14.0, 22.0),
            NSSize::new(bar_w, 5.0),
        ));
        bar_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);

        // 底部：更新时间 / 最近调用 / 限流状态
        let status_label = make_label(
            NSRect::new(NSPoint::new(14.0, 5.0), NSSize::new(bar_w, 14.0)),
            &status_font,
            &tertiary_color,
            NSTextAlignment::Left,
        );

        card.addSubview(&title_label);
        card.addSubview(&subtitle_label);
        card.addSubview(&ring_view);
        card.addSubview(&left_metric_label);
        card.addSubview(&right_metric_label);
        card.addSubview(&bar_view);
        card.addSubview(&status_label);
        root.addSubview(&card);

        let item = NSMenuItem::new(mtm);
        item.setView(Some(&root));
        ns_menu.insertItem_atIndex(&item, 0);

        Some(Self {
            title_label,
            subtitle_label,
            left_metric_label,
            right_metric_label,
            status_label,
            ring_view,
            bar_view,
            last_ring: Some(RingState::Empty),
        })
    }

    pub fn update(&mut self, data: &CardData<'_>) {
        use crate::icon::{
            render_progress_bar_rgba, render_ring_rgba, CARD_BAR_HEIGHT, CARD_BAR_WIDTH,
            CARD_RING_SIZE,
        };
        use objc2_app_kit::NSColor;
        use objc2_foundation::NSString;

        self.title_label
            .setStringValue(&NSString::from_str(data.title));
        self.subtitle_label
            .setStringValue(&NSString::from_str(data.subtitle));
        self.left_metric_label
            .setStringValue(&NSString::from_str(data.left_metric));
        self.right_metric_label
            .setStringValue(&NSString::from_str(data.right_metric));
        self.status_label
            .setStringValue(&NSString::from_str(data.status));

        let status_color = match data.status_tone {
            StatusTone::Normal => NSColor::colorWithSRGBRed_green_blue_alpha(0.56, 0.59, 0.66, 1.0),
            StatusTone::Warning => NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.78, 0.25, 1.0),
            StatusTone::Error => NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.42, 0.40, 1.0),
        };
        self.status_label.setTextColor(Some(&status_color));

        if self.last_ring != Some(data.ring_state) {
            let ring_rgba = render_ring_rgba(data.ring_state, CARD_RING_SIZE, false);
            if let Some(img) = rgba_to_nsimage(&ring_rgba, CARD_RING_SIZE, CARD_RING_SIZE, 46.0, 46.0)
            {
                self.ring_view.setImage(Some(&img));
            }
            let bar_rgba = render_progress_bar_rgba(data.ring_state, CARD_BAR_WIDTH, CARD_BAR_HEIGHT);
            if let Some(img) =
                rgba_to_nsimage(&bar_rgba, CARD_BAR_WIDTH, CARD_BAR_HEIGHT, 228.0, 5.0)
            {
                self.bar_view.setImage(Some(&img));
            }
            self.last_ring = Some(data.ring_state);
        }
    }
}

#[cfg(target_os = "macos")]
fn rgba_to_nsimage(
    rgba: &[u8],
    px_w: u32,
    px_h: u32,
    pt_w: f64,
    pt_h: f64,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSData, NSSize};
    use std::io::Cursor;

    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut png_bytes), px_w, px_h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }

    let data = NSData::with_bytes(&png_bytes);
    let img = NSImage::initWithData(NSImage::alloc(), &data)?;
    img.setSize(NSSize::new(pt_w, pt_h));
    Some(img)
}

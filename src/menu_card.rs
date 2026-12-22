#[cfg(target_os = "macos")]
use crate::icon::RingState;

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Normal,
    Warning,
    Error,
}

#[cfg(target_os = "macos")]
pub struct KeyCardData {
    pub key_id: Option<String>,
    pub is_active: bool,
    pub is_loading: bool,
    pub title: String,
    pub subtitle: String,
    pub left_metric: String,
    pub right_metric: String,
    pub status: String,
    pub status_tone: StatusTone,
    pub ring_state: RingState,
}

#[cfg(target_os = "macos")]
struct CardActionIvars {
    callback: Box<dyn Fn(&str)>,
    action_id: String,
}

#[cfg(target_os = "macos")]
objc2::define_class!(
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "TokenQuotaCardActionTarget"]
    #[ivars = CardActionIvars]
    struct CardActionTarget;

    impl CardActionTarget {
        #[unsafe(method(onClick:))]
        fn on_click(&self, _sender: Option<&objc2::runtime::AnyObject>) {
            let ivars = objc2::DefinedClass::ivars(self);
            (ivars.callback)(&ivars.action_id);
        }
    }
);

#[cfg(target_os = "macos")]
impl CardActionTarget {
    fn new(
        mtm: objc2_foundation::MainThreadMarker,
        action_id: String,
        callback: Box<dyn Fn(&str)>,
    ) -> objc2::rc::Retained<Self> {
        let this = objc2::MainThreadOnly::alloc(mtm);
        let this = this.set_ivars(CardActionIvars {
            callback,
            action_id,
        });
        unsafe { objc2::msg_send![super(this), init] }
    }
}

#[cfg(target_os = "macos")]
struct SingleCardView {
    menu_item: objc2::rc::Retained<objc2_app_kit::NSMenuItem>,
    card_box: objc2::rc::Retained<objc2_app_kit::NSBox>,
    check_button: objc2::rc::Retained<objc2_app_kit::NSButton>,
    refresh_button: objc2::rc::Retained<objc2_app_kit::NSButton>,
    title_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    subtitle_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    left_metric_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    right_metric_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    status_label: objc2::rc::Retained<objc2_app_kit::NSTextField>,
    ring_view: objc2::rc::Retained<objc2_app_kit::NSImageView>,
    bar_view: objc2::rc::Retained<objc2_app_kit::NSImageView>,
    _targets: Vec<objc2::rc::Retained<CardActionTarget>>,
    last_ring: Option<RingState>,
    last_active: Option<bool>,
    last_loading: Option<bool>,
}

#[cfg(target_os = "macos")]
pub struct MacMenuCardList {
    ns_menu: objc2::rc::Retained<objc2_app_kit::NSMenu>,
    cards: Vec<SingleCardView>,
    key_ids_sig: Vec<Option<String>>,
    on_action: std::rc::Rc<dyn Fn(&str)>,
}

#[cfg(target_os = "macos")]
const ROOT_W: f64 = 316.0;
#[cfg(target_os = "macos")]
const CARD_X: f64 = 10.0;
#[cfg(target_os = "macos")]
const CARD_W: f64 = ROOT_W - 20.0;
#[cfg(target_os = "macos")]
const CARD_H: f64 = 104.0;
#[cfg(target_os = "macos")]
const ROOT_H: f64 = CARD_H + 8.0;
#[cfg(target_os = "macos")]
const CONTENT_X: f64 = 38.0;
#[cfg(target_os = "macos")]
const RING_SIZE_PT: f64 = 40.0;
#[cfg(target_os = "macos")]
const BAR_H_PT: f64 = 5.0;

#[cfg(target_os = "macos")]
impl MacMenuCardList {
    pub fn attach_to_menu(
        menu: &tray_icon::menu::Menu,
        on_action: impl Fn(&str) + 'static,
    ) -> Option<Self> {
        use objc2_app_kit::NSMenu;
        use tray_icon::menu::ContextMenu;

        let ns_menu_ptr = menu.ns_menu().cast::<NSMenu>();
        if ns_menu_ptr.is_null() {
            return None;
        }
        let ns_menu = unsafe { objc2::rc::Retained::retain(ns_menu_ptr)? };

        Some(Self {
            ns_menu,
            cards: Vec::new(),
            key_ids_sig: Vec::new(),
            on_action: std::rc::Rc::new(on_action),
        })
    }

    pub fn sync(&mut self, items: &[KeyCardData]) {
        let Some(mtm) = objc2_foundation::MainThreadMarker::new() else {
            return;
        };

        let new_sig: Vec<Option<String>> = items.iter().map(|i| i.key_id.clone()).collect();
        if self.key_ids_sig != new_sig {
            for old in self.cards.drain(..) {
                self.ns_menu.removeItem(&old.menu_item);
            }
            for (idx, item) in items.iter().enumerate() {
                let is_first = idx == 0;
                let view = build_single_card(
                    mtm,
                    item.key_id.as_deref(),
                    is_first,
                    std::rc::Rc::clone(&self.on_action),
                );
                self.ns_menu
                    .insertItem_atIndex(&view.menu_item, idx as isize);
                self.cards.push(view);
            }
            self.key_ids_sig = new_sig;
        }

        for (card, data) in self.cards.iter_mut().zip(items.iter()) {
            update_single_card(mtm, card, data);
        }
    }
}

#[cfg(target_os = "macos")]
fn build_single_card(
    mtm: objc2_foundation::MainThreadMarker,
    key_id: Option<&str>,
    is_first: bool,
    on_action: std::rc::Rc<dyn Fn(&str)>,
) -> SingleCardView {
    use crate::icon::{
        render_progress_bar_rgba, render_ring_rgba, CARD_BAR_HEIGHT, CARD_BAR_WIDTH,
        CARD_RING_SIZE,
    };
    use objc2::sel;
    use objc2_app_kit::{
        NSBox, NSBoxType, NSButton, NSColor, NSFont, NSFontWeightMedium, NSFontWeightRegular,
        NSFontWeightSemibold, NSImage, NSImageScaling, NSImageView, NSLineBreakMode, NSMenuItem,
        NSTextAlignment, NSTextField, NSTitlePosition, NSView,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    let root_h = ROOT_H + if is_first { 2.0 } else { -2.0 };
    let card_y = 4.0;

    let root = NSView::initWithFrame(
        mtm.alloc::<NSView>(),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(ROOT_W, root_h)),
    );

    let card_box = NSBox::initWithFrame(
        mtm.alloc::<NSBox>(),
        NSRect::new(NSPoint::new(CARD_X, card_y), NSSize::new(CARD_W, CARD_H)),
    );
    card_box.setBoxType(NSBoxType::Custom);
    card_box.setTitlePosition(NSTitlePosition::NoTitle);
    card_box.setCornerRadius(14.0);
    card_box.setBorderWidth(0.9);
    card_box.setContentViewMargins(NSSize::new(0.0, 0.0));
    let card_fill = NSColor::colorWithSRGBRed_green_blue_alpha(0.13, 0.14, 0.17, 0.92);
    let card_border = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.10);
    card_box.setFillColor(&card_fill);
    card_box.setBorderColor(&card_border);

    let primary_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.97, 0.98, 1.0, 1.0);
    let secondary_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.72, 0.75, 0.81, 1.0);
    let tertiary_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.57, 0.60, 0.67, 1.0);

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

    let title_font = NSFont::boldSystemFontOfSize(14.0);
    let subtitle_font = NSFont::systemFontOfSize_weight(11.0, unsafe { NSFontWeightRegular });
    let metric_left_font =
        NSFont::monospacedDigitSystemFontOfSize_weight(11.5, unsafe { NSFontWeightSemibold });
    let metric_right_font =
        NSFont::monospacedDigitSystemFontOfSize_weight(10.5, unsafe { NSFontWeightMedium });
    let status_font = NSFont::systemFontOfSize_weight(10.0, unsafe { NSFontWeightRegular });

    let mut targets: Vec<objc2::rc::Retained<CardActionTarget>> = Vec::new();

    // 左侧：勾选此 Key 显示在状态栏的按钮（SF Symbol: checkmark.circle.fill / circle）
    let check_button = NSButton::initWithFrame(
        mtm.alloc::<NSButton>(),
        NSRect::new(NSPoint::new(10.0, 62.0), NSSize::new(22.0, 22.0)),
    );
    check_button.setBordered(false);
    check_button.setTitle(&NSString::from_str(""));
    check_button.setToolTip(Some(&NSString::from_str("勾选以在顶部状态栏显示此额度")));

    if let Some(kid) = key_id {
        let cb = std::rc::Rc::clone(&on_action);
        let t = CardActionTarget::new(
            mtm,
            format!("key:select:{kid}"),
            Box::new(move |id| cb(id)),
        );
        let obj: &objc2::runtime::AnyObject = unsafe {
            &*(objc2::rc::Retained::as_ptr(&t).cast::<objc2::runtime::AnyObject>())
        };
        unsafe {
            check_button.setTarget(Some(obj));
            check_button.setAction(Some(sel!(onClick:)));
        }
        targets.push(t);
    } else {
        check_button.setHidden(true);
    }

    // 右侧：独立刷新按钮（SF Symbol: arrow.clockwise）
    let refresh_button = NSButton::initWithFrame(
        mtm.alloc::<NSButton>(),
        NSRect::new(
            NSPoint::new(CARD_W - 10.0 - 22.0, 62.0),
            NSSize::new(22.0, 22.0),
        ),
    );
    refresh_button.setBordered(false);
    refresh_button.setTitle(&NSString::from_str(""));
    refresh_button.setToolTip(Some(&NSString::from_str("立即刷新此 Key")));
    if let Some(sym_img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("arrow.clockwise"),
        Some(&NSString::from_str("刷新")),
    ) {
        refresh_button.setImage(Some(&sym_img));
    }
    let refresh_tint = NSColor::colorWithSRGBRed_green_blue_alpha(0.76, 0.80, 0.86, 1.0);
    refresh_button.setContentTintColor(Some(&refresh_tint));

    if let Some(kid) = key_id {
        let cb = std::rc::Rc::clone(&on_action);
        let t = CardActionTarget::new(
            mtm,
            format!("key:refresh:{kid}"),
            Box::new(move |id| cb(id)),
        );
        let obj: &objc2::runtime::AnyObject = unsafe {
            &*(objc2::rc::Retained::as_ptr(&t).cast::<objc2::runtime::AnyObject>())
        };
        unsafe {
            refresh_button.setTarget(Some(obj));
            refresh_button.setAction(Some(sel!(onClick:)));
        }
        targets.push(t);
    } else {
        refresh_button.setHidden(true);
    }

    // 顶部右侧大圆环（紧邻刷新按钮左侧）
    let ring_x = CARD_W - 10.0 - 22.0 - 8.0 - RING_SIZE_PT;
    let init_ring_rgba = render_ring_rgba(RingState::Empty, CARD_RING_SIZE, false);
    let init_ring_img =
        rgba_to_nsimage(&init_ring_rgba, CARD_RING_SIZE, CARD_RING_SIZE, RING_SIZE_PT, RING_SIZE_PT)
            .expect("ring image");
    let ring_view = NSImageView::imageViewWithImage(&init_ring_img, mtm);
    ring_view.setFrame(NSRect::new(
        NSPoint::new(ring_x, 53.0),
        NSSize::new(RING_SIZE_PT, RING_SIZE_PT),
    ));
    ring_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);

    // 顶部中间：套餐名 + 账号/Key 副标题
    let title_x = if key_id.is_some() { CONTENT_X } else { 14.0 };
    let title_w = ring_x - title_x - 8.0;
    let title_label = make_label(
        NSRect::new(NSPoint::new(title_x, 73.0), NSSize::new(title_w, 19.0)),
        &title_font,
        &primary_color,
        NSTextAlignment::Left,
    );
    let subtitle_label = make_label(
        NSRect::new(NSPoint::new(title_x, 55.0), NSSize::new(title_w, 16.0)),
        &subtitle_font,
        &secondary_color,
        NSTextAlignment::Left,
    );

    // 中部：剩余金额（左） + 已用 / 总额（右）
    let bar_x = if key_id.is_some() { CONTENT_X } else { 14.0 };
    let bar_w = CARD_W - bar_x - 14.0;
    let left_metric_label = make_label(
        NSRect::new(NSPoint::new(bar_x, 31.0), NSSize::new(104.0, 16.0)),
        &metric_left_font,
        &primary_color,
        NSTextAlignment::Left,
    );
    let right_metric_label = make_label(
        NSRect::new(
            NSPoint::new(bar_x + 100.0, 31.0),
            NSSize::new(bar_w - 100.0, 16.0),
        ),
        &metric_right_font,
        &secondary_color,
        NSTextAlignment::Right,
    );

    // 圆角水平进度条
    let init_bar_rgba = render_progress_bar_rgba(RingState::Empty, CARD_BAR_WIDTH, CARD_BAR_HEIGHT);
    let init_bar_img =
        rgba_to_nsimage(&init_bar_rgba, CARD_BAR_WIDTH, CARD_BAR_HEIGHT, bar_w, BAR_H_PT)
            .expect("bar image");
    let bar_view = NSImageView::imageViewWithImage(&init_bar_img, mtm);
    bar_view.setFrame(NSRect::new(
        NSPoint::new(bar_x, 22.0),
        NSSize::new(bar_w, BAR_H_PT),
    ));
    bar_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);

    // 底部：更新时间 / 最近调用 / 限流状态
    let status_label = make_label(
        NSRect::new(NSPoint::new(bar_x, 5.0), NSSize::new(bar_w, 14.0)),
        &status_font,
        &tertiary_color,
        NSTextAlignment::Left,
    );

    card_box.addSubview(&check_button);
    card_box.addSubview(&title_label);
    card_box.addSubview(&subtitle_label);
    card_box.addSubview(&ring_view);
    card_box.addSubview(&refresh_button);
    card_box.addSubview(&left_metric_label);
    card_box.addSubview(&right_metric_label);
    card_box.addSubview(&bar_view);
    card_box.addSubview(&status_label);
    root.addSubview(&card_box);

    let menu_item = NSMenuItem::new(mtm);
    menu_item.setView(Some(&root));

    SingleCardView {
        menu_item,
        card_box,
        check_button,
        refresh_button,
        title_label,
        subtitle_label,
        left_metric_label,
        right_metric_label,
        status_label,
        ring_view,
        bar_view,
        _targets: targets,
        last_ring: Some(RingState::Empty),
        last_active: None,
        last_loading: None,
    }
}

#[cfg(target_os = "macos")]
fn update_single_card(
    _mtm: objc2_foundation::MainThreadMarker,
    card: &mut SingleCardView,
    data: &KeyCardData,
) {
    use crate::icon::{
        render_progress_bar_rgba, render_ring_rgba, CARD_BAR_HEIGHT, CARD_BAR_WIDTH,
        CARD_RING_SIZE,
    };
    use objc2_app_kit::{NSColor, NSImage};
    use objc2_foundation::NSString;

    card.title_label
        .setStringValue(&NSString::from_str(&data.title));
    card.subtitle_label
        .setStringValue(&NSString::from_str(&data.subtitle));
    card.left_metric_label
        .setStringValue(&NSString::from_str(&data.left_metric));
    card.right_metric_label
        .setStringValue(&NSString::from_str(&data.right_metric));
    card.status_label
        .setStringValue(&NSString::from_str(&data.status));

    let status_color = match data.status_tone {
        StatusTone::Normal => NSColor::colorWithSRGBRed_green_blue_alpha(0.57, 0.60, 0.67, 1.0),
        StatusTone::Warning => NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.78, 0.25, 1.0),
        StatusTone::Error => NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.42, 0.40, 1.0),
    };
    card.status_label.setTextColor(Some(&status_color));

    if card.last_active != Some(data.is_active) && data.key_id.is_some() {
        let (sym_name, tint, border, fill) = if data.is_active {
            (
                "checkmark.circle.fill",
                NSColor::colorWithSRGBRed_green_blue_alpha(0.19, 0.82, 0.35, 1.0),
                NSColor::colorWithSRGBRed_green_blue_alpha(0.19, 0.82, 0.35, 0.42),
                NSColor::colorWithSRGBRed_green_blue_alpha(0.14, 0.16, 0.19, 0.95),
            )
        } else {
            (
                "circle",
                NSColor::colorWithSRGBRed_green_blue_alpha(0.58, 0.61, 0.68, 0.85),
                NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.10),
                NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.13, 0.16, 0.88),
            )
        };
        if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(sym_name),
            None,
        ) {
            card.check_button.setImage(Some(&img));
        }
        card.check_button.setContentTintColor(Some(&tint));
        card.card_box.setBorderColor(&border);
        card.card_box.setFillColor(&fill);
        card.last_active = Some(data.is_active);
    }

    if card.last_loading != Some(data.is_loading) {
        let refresh_tint = if data.is_loading {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.22, 0.74, 0.97, 1.0)
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.76, 0.80, 0.86, 1.0)
        };
        card.refresh_button.setContentTintColor(Some(&refresh_tint));
        card.refresh_button.setEnabled(!data.is_loading);
        card.last_loading = Some(data.is_loading);
    }

    if card.last_ring != Some(data.ring_state) {
        let ring_rgba = render_ring_rgba(data.ring_state, CARD_RING_SIZE, false);
        if let Some(img) =
            rgba_to_nsimage(&ring_rgba, CARD_RING_SIZE, CARD_RING_SIZE, RING_SIZE_PT, RING_SIZE_PT)
        {
            card.ring_view.setImage(Some(&img));
        }
        let bar_w = CARD_W - CONTENT_X - 14.0;
        let bar_rgba = render_progress_bar_rgba(data.ring_state, CARD_BAR_WIDTH, CARD_BAR_HEIGHT);
        if let Some(img) = rgba_to_nsimage(&bar_rgba, CARD_BAR_WIDTH, CARD_BAR_HEIGHT, bar_w, BAR_H_PT)
        {
            card.bar_view.setImage(Some(&img));
        }
        card.last_ring = Some(data.ring_state);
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

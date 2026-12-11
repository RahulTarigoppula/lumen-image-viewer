//! Small reusable widgets with a consistent look.
//!
//! Every surface should build from these instead of styling egui widgets by hand:
//!
//! | Need | Helper |
//! |---|---|
//! | Window with title row and close button | [`app_window`] |
//! | Modal dialog | [`modal`], [`modal_title`], [`modal_body`], [`dialog_buttons`], [`show_confirm`], [`show_prompt`] |
//! | Label / control form rows | [`form_row`] |
//! | Scroll bars that show when content is cut | [`visible_scrollbars`] (already on in windows and modals) |
//! | Buttons | [`primary_button`], [`danger_button`], [`success_button`], [`secondary_button`], [`icon_button`], [`labeled_icon_button`] |
//! | Slider (+ value box, double-click reset, centre fill) | [`Slider`] (drop-in for `egui::Slider`) |
//! | Number field | [`value_box`] around an `egui::DragValue` |
//! | Checkbox / radio | [`checkbox`], [`radio`], [`radio_value`] |
//! | Color well with picker | [`color_button`], [`color_button_rgba`] |
//! | Segmented control | [`segmented`], [`segmented_value`], [`segmented_with_tips`] |
//! | Combo / collapsing carets | [`combo`], [`combo_caret`], [`collapse_caret`] |
//! | Menu rows | [`menu_item`], [`menu_toggle`], [`menu_check`], [`submenu`] |
//! | Shortcuts | [`keycap`], [`shortcut_keys`], [`paint_shortcut_keys`], [`shortcut_sheet`] (a ? help sheet) |
//! | Section label | [`section_title`] |
//! | Keyboard focus ring | [`focus_ring`], [`focus_ring_circle`], [`paint_focus_ring`] |
//! | Empty folder, no results, errors | [`empty_state`], [`error_state`] |
//! | Notifications | [`Toasts`] |
//!
//! One rule for the background: a [`modal`] blocks the app until answered and dims
//! it with the scrim; an [`app_window`] is a floating tool window, the app stays
//! usable behind it and is never dimmed.

use super::icons as I;
use super::theme::{self, mix, radius, size, text, Palette};
use egui::emath::Numeric;
use egui::{Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetText};
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

// ====================================================================== focus

/// Keys that move the keyboard focus (or the browser's focused cell).
fn is_nav_key(k: egui::Key) -> bool {
    use egui::Key::*;
    matches!(k, Tab | ArrowUp | ArrowDown | ArrowLeft | ArrowRight | Home | End | PageUp | PageDown)
}

/// Whether focus rings show next: on after a navigation key, off after any
/// pointer press (a click never shows one).
fn keyboard_focus_next(was: bool, nav_key: bool, pointer_pressed: bool) -> bool {
    !pointer_pressed && (was || nav_key)
}

fn keyboard_focus_id() -> Id {
    Id::new("lumen-keyboard-focus")
}

/// True when the keyboard focus should be drawn: after Tab / arrow-key
/// navigation, until the next mouse press. Cheap; call it every frame.
pub fn keyboard_focus_visible(ctx: &egui::Context) -> bool {
    let (nav, pointer) = ctx.input(|i| (i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, .. } if is_nav_key(*key))), i.pointer.any_pressed()));
    ctx.data_mut(|d| {
        let v = d.get_temp_mut_or(keyboard_focus_id(), false);
        *v = keyboard_focus_next(*v, nav, pointer);
        *v
    })
}

/// Hide focus rings until the next navigation key (a folder was opened: the
/// focus there was not moved by the user).
pub fn clear_keyboard_focus(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(keyboard_focus_id(), false));
}

/// THE focus ring around `rect` (corner radius `corner`): [`theme::focus_ring`]
/// drawn [`theme::FOCUS_GAP`] outside it.
pub fn paint_focus_ring(painter: &egui::Painter, rect: Rect, corner: u8, p: &Palette) {
    let s = theme::focus_ring(p);
    let out = theme::FOCUS_GAP + s.width;
    painter.rect_stroke(rect.expand(out), CornerRadius::same(corner.saturating_add(out as u8)), s, StrokeKind::Inside);
}

/// Draw the focus ring around `rect` when `resp` has the focus and the user is
/// navigating with the keyboard.
pub fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, corner: u8) {
    if keyboard_focus_visible(ui.ctx()) && resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, corner, &theme::palette(ui.ctx()));
    }
}

/// [`focus_ring`] for a round control of radius `r` centered on `c`.
pub fn focus_ring_circle(ui: &Ui, resp: &Response, c: Pos2, r: f32) {
    if keyboard_focus_visible(ui.ctx()) && resp.has_focus() {
        let s = theme::focus_ring(&theme::palette(ui.ctx()));
        ui.painter().circle_stroke(c, r + theme::FOCUS_GAP + s.width / 2.0, s);
    }
}

// ====================================================================== empty states

/// A centered empty state in the space left in `ui`: a 48 pt faint icon, a
/// 15 pt semibold title, a muted body (at most 360 wide) and an optional
/// button, whose response is returned.
pub fn empty_state(ui: &mut Ui, p: &Palette, icon: &str, title: &str, body: &str, action: Option<&str>) -> Option<Response> {
    state_block(ui, p, icon, p.faint, title, body, action)
}

/// [`empty_state`] for an error: a warning icon in the danger color.
pub fn error_state(ui: &mut Ui, p: &Palette, title: &str, body: &str, action: Option<&str>) -> Option<Response> {
    state_block(ui, p, I::WARNING, p.danger, title, body, action)
}

fn state_block(ui: &mut Ui, p: &Palette, icon: &str, icon_color: Color32, title: &str, body: &str, action: Option<&str>) -> Option<Response> {
    let area = ui.available_rect_before_wrap();
    let wrap = (area.width() - 2.0 * theme::space::XXL).clamp(80.0, 360.0);
    let centered = |t: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(t.to_string(), font, color, wrap);
        job.halign = Align::Center;
        ui.painter().layout_job(job)
    };
    let title_g = centered(title, text::title(), p.text);
    let body_g = (!body.is_empty()).then(|| centered(body, text::body(), p.muted));
    let (icon_h, gap) = (48.0, theme::space::L);
    let mut h = icon_h + gap + title_g.size().y;
    if let Some(g) = &body_g {
        h += theme::space::XS + g.size().y;
    }
    if action.is_some() {
        h += theme::space::XL + size::CONTROL;
    }
    // A little above the middle reads as centered.
    let cx = area.center().x;
    let mut y = area.min.y + ((area.height() - h) * 0.45).max(theme::space::L);
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    painter.text(Pos2::new(cx, y + icon_h / 2.0), Align2::CENTER_CENTER, icon, FontId::proportional(icon_h), icon_color);
    y += icon_h + gap;
    let th = title_g.size().y;
    painter.galley(Pos2::new(cx, y), title_g, p.text);
    y += th;
    if let Some(g) = body_g {
        y += theme::space::XS;
        let bh = g.size().y;
        painter.galley(Pos2::new(cx, y), g, p.muted);
        y += bh;
    }
    let resp = action.map(|a| {
        y += theme::space::XL;
        let w = ui.painter().layout_no_wrap(a.to_string(), text::body(), p.text).size().x + 2.0 * ui.spacing().button_padding.x;
        let r = Rect::from_center_size(Pos2::new(cx, y + size::CONTROL / 2.0), Vec2::new(w.max(80.0), size::CONTROL));
        ui.put(r, egui::Button::new(button_text(a)).min_size(r.size()))
    });
    ui.advance_cursor_after_rect(area);
    resp
}

// ====================================================================== buttons

/// Square icon button with hover highlight and tooltip. `selected` uses the one
/// selected style (soft accent fill, accent icon).
pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str, selected: bool) -> Response {
    icon_button_sized(ui, icon, tip, selected, 30.0, 17.0)
}

/// The name a screen reader says for a button with tooltip `tip`: the text
/// before the shortcut or details in brackets ("Rotate left (Ctrl+L)" says
/// "Rotate left").
pub fn accessible_name(tip: &str) -> &str {
    let name = tip.split_once(" (").map_or(tip, |(a, _)| a).trim();
    if name.is_empty() {
        tip.trim()
    } else {
        name
    }
}

/// Names a painted button for screen readers; `selected` (a toggle that is on) is said too.
fn button_info(resp: &Response, enabled: bool, name: &str, selected: bool) {
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, enabled, name);
        if selected {
            info.selected = Some(true);
        }
        info
    });
}

pub fn icon_button_sized(ui: &mut Ui, icon: &str, tip: &str, selected: bool, size: f32, font: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let vis = ui.visuals();
    let hovered = resp.hovered();
    let bg = if selected {
        vis.selection.bg_fill
    } else if resp.is_pointer_button_down_on() {
        vis.widgets.active.weak_bg_fill
    } else if hovered {
        vis.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let fg = if selected {
        vis.selection.stroke.color
    } else if hovered {
        vis.strong_text_color()
    } else {
        vis.text_color()
    };
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, CornerRadius::same(radius::CONTROL), bg);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(font), fg);
        focus_ring(ui, &resp, rect, radius::CONTROL);
    }
    button_info(&resp, ui.is_enabled(), accessible_name(tip), selected);
    if !tip.is_empty() {
        resp.on_hover_text(tip)
    } else {
        resp
    }
}

/// Flat toolbar button with an icon and a short label ("Histogram", "Swap"),
/// in the [`icon_button`] style: 30 pt tall, transparent until hovered,
/// `selected` in the one selected style. For toolbars that show labels when
/// there is room and fall back to [`icon_button`] when narrow; see
/// [`labeled_icon_button_width`].
pub fn labeled_icon_button(ui: &mut Ui, icon: &str, label: &str, tip: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(labeled_icon_button_width(ui, label), 30.0), Sense::click());
    let vis = ui.visuals();
    let hovered = resp.hovered();
    let bg = if selected {
        vis.selection.bg_fill
    } else if resp.is_pointer_button_down_on() {
        vis.widgets.active.weak_bg_fill
    } else if hovered {
        vis.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let fg = if selected {
        vis.selection.stroke.color
    } else if hovered {
        vis.strong_text_color()
    } else {
        vis.text_color()
    };
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(radius::CONTROL), bg);
        let x = rect.left() + 8.0;
        painter.text(egui::pos2(x + size::ICON_TOOLBAR / 2.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(size::ICON_TOOLBAR), fg);
        let g = painter.layout_no_wrap(label.to_string(), text::body(), fg);
        painter.galley(egui::pos2(x + size::ICON_TOOLBAR + 6.0, rect.center().y - g.size().y / 2.0), g, fg);
        focus_ring(ui, &resp, rect, radius::CONTROL);
    }
    button_info(&resp, ui.is_enabled(), if label.trim().is_empty() { accessible_name(tip) } else { label }, selected);
    if !tip.is_empty() {
        resp.on_hover_text(tip)
    } else {
        resp
    }
}

/// Width of a [`labeled_icon_button`] with `label`: 8 pt padding, the 16 pt
/// icon, a 6 pt gap, the label and 10 pt padding.
pub fn labeled_icon_button_width(ui: &Ui, label: &str) -> f32 {
    let w = ui.painter().layout_no_wrap(label.to_string(), text::body(), Color32::WHITE).size().x;
    (8.0 + size::ICON_TOOLBAR + 6.0 + w + 10.0).round()
}

/// A toolbar button that opens a menu ("Show"): a [`labeled_icon_button`]
/// with a caret after the label, drawn selected while `open`. Show the menu
/// with `egui::Popup::menu(&response)`. Width: [`labeled_menu_button_width`].
pub fn labeled_menu_button(ui: &mut Ui, icon: &str, label: &str, tip: &str, open: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(labeled_menu_button_width(ui, label), 30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let vis = ui.visuals();
        let hovered = resp.hovered();
        let bg = if open {
            vis.selection.bg_fill
        } else if resp.is_pointer_button_down_on() {
            vis.widgets.active.weak_bg_fill
        } else if hovered {
            vis.widgets.hovered.weak_bg_fill
        } else {
            Color32::TRANSPARENT
        };
        let fg = if open {
            vis.selection.stroke.color
        } else if hovered {
            vis.strong_text_color()
        } else {
            vis.text_color()
        };
        let muted = theme::palette(ui.ctx()).muted;
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(radius::CONTROL), bg);
        let x = rect.left() + 8.0;
        painter.text(egui::pos2(x + size::ICON_TOOLBAR / 2.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(size::ICON_TOOLBAR), fg);
        let g = painter.layout_no_wrap(label.to_string(), text::body(), fg);
        let lx = x + size::ICON_TOOLBAR + 6.0;
        let caret_x = lx + g.size().x + 6.0 + size::ICON_CARET / 2.0;
        painter.galley(egui::pos2(lx, rect.center().y - g.size().y / 2.0), g, fg);
        paint_caret(painter, egui::pos2(caret_x, rect.center().y), std::f32::consts::FRAC_PI_2, size::ICON_CARET, if open { fg } else { muted });
        focus_ring(ui, &resp, rect, radius::CONTROL);
    }
    if !tip.is_empty() {
        resp.on_hover_text(tip)
    } else {
        resp
    }
}

/// Width of a [`labeled_menu_button`] with `label`: a
/// [`labeled_icon_button`] plus the caret and its gap.
pub fn labeled_menu_button_width(ui: &Ui, label: &str) -> f32 {
    labeled_icon_button_width(ui, label) + 6.0 + size::ICON_CARET
}

/// Run `add` with button visuals filled with `fill` and `fg` text in every state
/// (hover lightens, press darkens), no border.
fn filled_button_scope<R>(ui: &mut Ui, fill: Color32, fg: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        let lift = if theme::text_on(fill) == Color32::WHITE { Color32::WHITE } else { Color32::BLACK };
        let w = &mut ui.visuals_mut().widgets;
        for (v, t) in [(&mut w.inactive, 0.0), (&mut w.hovered, 0.10), (&mut w.active, 0.18)] {
            let c = mix(fill, lift, t);
            v.bg_fill = c;
            v.weak_bg_fill = c;
            v.bg_stroke = Stroke::NONE;
            v.fg_stroke = Stroke::new(1.0, fg);
        }
        add(ui)
    })
    .inner
}

fn button_text(text: &str) -> RichText {
    RichText::new(text).font(text::body())
}

/// The one filled accent button of a surface (Apply, Convert, Print, OK...).
/// Place it last (right-most) in a row of dialog buttons; see [`dialog_buttons`].
pub fn primary_button(ui: &mut Ui, p: &Palette, text: &str) -> Response {
    primary_button_enabled(ui, p, true, text)
}

/// [`primary_button`] that can be disabled (drawn faded, not clickable).
pub fn primary_button_enabled(ui: &mut Ui, p: &Palette, enabled: bool, text: &str) -> Response {
    filled_button_scope(ui, p.accent_fill, p.on_accent, |ui| ui.add_enabled(enabled, egui::Button::new(button_text(text)).min_size(Vec2::new(88.0, size::CONTROL))))
}

/// Filled red button for destructive confirmations (Delete, Discard, Overwrite).
pub fn danger_button(ui: &mut Ui, p: &Palette, text: &str) -> Response {
    filled_button_scope(ui, p.danger_fill, Color32::WHITE, |ui| ui.add(egui::Button::new(button_text(text)).min_size(Vec2::new(88.0, size::CONTROL))))
}

/// Filled green button for a "keep" call to action (one per surface).
#[allow(dead_code)] // Used by the compare surface.
pub fn success_button(ui: &mut Ui, p: &Palette, text: &str) -> Response {
    filled_button_scope(ui, p.success_fill, Color32::WHITE, |ui| ui.add(egui::Button::new(button_text(text)).min_size(Vec2::new(0.0, size::CONTROL))))
}

/// Standard bordered button at the standard control height (Cancel, Close, Back...).
pub fn secondary_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(button_text(text)).min_size(Vec2::new(80.0, size::CONTROL)))
}

/// What a dialog button does: decides its fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// Filled accent.
    Primary,
    /// Filled red, for destructive actions.
    Danger,
}

/// Right-aligned `[cancel] [confirm]` buttons, confirm last, with the standard gap
/// above. Returns `Some(true)` when confirm was clicked, `Some(false)` for cancel.
pub fn dialog_buttons(ui: &mut Ui, p: &Palette, cancel: &str, confirm: &str, kind: ButtonKind, enabled: bool) -> Option<bool> {
    let mut out = None;
    ui.add_space(theme::space::BUTTONS_GAP);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let r = match kind {
            ButtonKind::Primary => primary_button_enabled(ui, p, enabled, confirm),
            ButtonKind::Danger => ui.add_enabled_ui(enabled, |ui| danger_button(ui, p, confirm)).inner,
        };
        if r.clicked() {
            out = Some(true);
        }
        if secondary_button(ui, cancel).clicked() {
            out = Some(false);
        }
    });
    out
}

pub fn separator_v(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 22.0), Sense::hover());
    let c = ui.visuals().widgets.noninteractive.bg_stroke.color;
    ui.painter().line_segment([rect.center_top(), rect.center_bottom()], Stroke::new(1.0, c));
}

/// Section label above a card or group: 11 pt semibold, sentence case, muted.
/// Pass the text in sentence case ("Viewer & thumbnails").
pub fn section_title(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).font(text::caption()).color(p.muted));
    ui.add_space(2.0);
}

/// One form row: `label` in a [`size::LABEL_W`] column, vertically centred on the
/// control(s) that `add` lays out to its right. Stack rows with
/// [`FORM_ROW_GAP`] between them (`ui.spacing_mut().item_spacing.y = FORM_ROW_GAP`).
pub fn form_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(size::LABEL_W, size::CONTROL), Sense::hover());
        if !label.is_empty() {
            let p = theme::palette(ui.ctx());
            let g = ui.painter().layout_no_wrap(label.to_string(), text::body(), p.text);
            let pos = egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0);
            ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(pos, g, p.text);
        }
        add(ui)
    })
    .inner
}

/// Vertical gap between [`form_row`]s.
pub const FORM_ROW_GAP: f32 = 6.0;

/// `text` shortened from the start ("...\Photos\2026") so it fits in `max_w`
/// points in `font`: the end of a path is the part that tells folders apart.
pub fn elide_start(ui: &Ui, text: &str, font: FontId, max_w: f32) -> String {
    let fits = |t: &str| ui.painter().layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x <= max_w;
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // Binary search the number of leading characters to drop.
    let (mut lo, mut hi) = (1, chars.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if fits(&format!("...{}", chars[mid..].iter().collect::<String>())) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    format!("...{}", chars[lo.min(chars.len())..].iter().collect::<String>())
}

/// One key / value row (info panels): 96 pt muted key, 12.5 pt value that wraps,
/// at least 20 pt tall with 2 pt between rows. (The viewer's info panel uses a
/// grid of these rows instead; kept for one-off key / value lines.)
#[allow(dead_code)]
pub fn kv_row(ui: &mut Ui, p: &Palette, key: &str, value: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(size::LABEL_W, 20.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(size::LABEL_W);
                ui.add(egui::Label::new(RichText::new(key).color(p.muted).size(text::SMALL)).truncate());
            });
            ui.add(egui::Label::new(RichText::new(value).size(12.5)).wrap());
        });
    });
}

/// Color well: a 36 x 24 pt rounded swatch with a ring that stays visible on any
/// card (white on a light card, black on a dark one); click for a color picker.
/// Drop-in for `ui.color_edit_button_srgb`; returns a response marked changed.
pub fn color_button(ui: &mut Ui, rgb: &mut [u8; 3]) -> Response {
    let mut c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    let mut resp = color_well(ui, &mut c, egui::color_picker::Alpha::Opaque);
    if resp.changed() {
        *rgb = [c.r(), c.g(), c.b()];
        resp.mark_changed();
    }
    resp
}

/// [`color_button`] for a straight-alpha color (`alpha`: show the alpha slider).
pub fn color_button_rgba(ui: &mut Ui, c: &mut Color32, alpha: bool) -> Response {
    color_well(ui, c, if alpha { egui::color_picker::Alpha::OnlyBlend } else { egui::color_picker::Alpha::Opaque })
}

fn color_well(ui: &mut Ui, c: &mut Color32, alpha: egui::color_picker::Alpha) -> Response {
    let p = theme::palette(ui.ctx());
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(36.0, size::COMPACT), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let cr = CornerRadius::same(radius::SMALL);
        let r = rect.shrink(2.0);
        if c.a() < 255 {
            // Checker behind a translucent color.
            let half = Rect::from_min_max(r.min, egui::pos2(r.center().x, r.max.y));
            painter.rect_filled(r, cr, Color32::WHITE);
            painter.rect_filled(half, cr, Color32::from_gray(190));
        }
        painter.rect_filled(r, cr, *c);
        let luma = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
        let ring = if p.dark { Color32::from_white_alpha(if luma < 60.0 { 110 } else { 60 }) } else { Color32::from_black_alpha(if luma > 200.0 { 110 } else { 40 }) };
        painter.rect_stroke(r, cr, Stroke::new(1.0, ring), StrokeKind::Inside);
        if resp.hovered() {
            painter.rect_stroke(rect, CornerRadius::same(radius::CONTROL), Stroke::new(1.0, p.muted), StrokeKind::Inside);
        }
        focus_ring(ui, &resp, rect, radius::CONTROL);
    }
    resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        changed = egui::color_picker::color_picker_color32(ui, c, alpha);
    });
    if changed {
        resp.mark_changed();
    }
    resp
}

/// Five clickable stars. Returns a new rating if clicked (the lit star again
/// clears the rating).
pub fn star_rating(ui: &mut Ui, rating: u8, size: f32, p: &Palette) -> Option<u8> {
    stars(ui, rating, size, p, |_, _| None)
}

/// Width of [`stars`] at `size`.
pub fn stars_width(size: f32) -> f32 {
    5.0 * (size + 4.0) + 4.0
}

/// [`star_rating`] with a tooltip per star: `tip(n, clears)` (`clears`: a click
/// on star `n` clears the rating). Hovering star n lights stars 1 to n, so the
/// rating a click gives shows before the click.
pub fn stars(ui: &mut Ui, rating: u8, size: f32, p: &Palette, tip: impl Fn(u8, bool) -> Option<String>) -> Option<u8> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let cells: Vec<(Rect, Response)> = (0..5).map(|_| ui.allocate_exact_size(Vec2::splat(size + 4.0), Sense::click())).collect();
        let hover = cells.iter().position(|(_, r)| r.hovered()).map(|i| i as u8 + 1);
        for (i, (rect, resp)) in cells.into_iter().enumerate() {
            let n = i as u8 + 1;
            let lit = n <= hover.unwrap_or(rating);
            // Hovering below the rating: the stars a click would take away keep
            // their color as outlines.
            let color = if lit || n <= rating { p.star } else if hover.is_some() { p.muted } else { p.faint };
            let font = if lit { super::theme::icon_fill(size) } else { FontId::proportional(size) };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, I::STAR, font, color);
            let resp = match tip(n, n == rating) {
                Some(t) => resp.on_hover_text(t),
                None => resp,
            };
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                out = Some(if rating == n { 0 } else { n });
            }
        }
    });
    out
}

// ====================================================================== slider

/// Pixel geometry shared by painting and pointer mapping.
struct Rail {
    x0: f32,
    x1: f32,
    min: f64,
    max: f64,
    log: bool,
}

impl Rail {
    /// Log scale offset for ranges that start at 0 (so 0 is still reachable).
    fn log_c(&self) -> f64 {
        if self.min > 0.0 { 0.0 } else { (self.max.abs() * 1e-3).max(1e-6) }
    }
    fn t_of(&self, v: f64) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        let v = v.clamp(self.min, self.max);
        let t = if self.log && self.min >= 0.0 {
            let c = self.log_c();
            ((v + c) / (self.min + c)).ln() / ((self.max + c) / (self.min + c)).ln()
        } else {
            (v - self.min) / (self.max - self.min)
        };
        t.clamp(0.0, 1.0) as f32
    }
    fn v_of(&self, t: f32) -> f64 {
        let t = t.clamp(0.0, 1.0) as f64;
        if self.log && self.min >= 0.0 {
            let c = self.log_c();
            (self.min + c) * ((self.max + c) / (self.min + c)).powf(t) - c
        } else {
            self.min + t * (self.max - self.min)
        }
    }
    fn x_of(&self, v: f64) -> f32 {
        egui::lerp(self.x0..=self.x1, self.t_of(v))
    }
}

type Formatter<'a> = Box<dyn 'a + Fn(f64, RangeInclusive<usize>) -> String>;
type Parser<'a> = Box<dyn 'a + Fn(&str) -> Option<f64>>;

/// Lumen's slider: 4 pt rail, round 14 pt knob, accent fill, and a fixed-width
/// value box ([`value_box`]) on the right.
///
/// A drop-in replacement for `egui::Slider` (same builder names: `suffix`, `prefix`,
/// `step_by`, `fixed_decimals`, `logarithmic`, `custom_formatter`, `custom_parser`,
/// `show_value`, `clamping`), plus:
/// - [`Slider::default_value`]: double-click the rail to reset to it.
/// - [`Slider::bipolar`] / [`Slider::origin`]: fill from a centre value (0 for
///   Exposure, Contrast, Hue...) with a centre tick, instead of from the left.
/// - [`Slider::width`]: rail width (default `spacing.slider_width`).
///
/// ```ignore
/// ui.add(widgets::Slider::new(&mut exposure, -5.0..=5.0).bipolar().default_value(0.0).fixed_decimals(2).suffix(" EV"));
/// ```
/// Keyboard: Tab focuses it, arrows / Page Up / Page Down / Home / End change the value.
/// Values are always clamped to the range.
pub struct Slider<'a, N: Numeric> {
    value: &'a mut N,
    range: RangeInclusive<N>,
    default: Option<f64>,
    origin: Option<f64>,
    step: Option<f64>,
    decimals: Option<usize>,
    log: bool,
    prefix: String,
    suffix: String,
    show_value: bool,
    width: Option<f32>,
    value_width: f32,
    formatter: Option<Formatter<'a>>,
    parser: Option<Parser<'a>>,
}

impl<'a, N: Numeric> Slider<'a, N> {
    pub fn new(value: &'a mut N, range: RangeInclusive<N>) -> Self {
        Slider {
            value,
            range,
            default: None,
            origin: None,
            step: None,
            decimals: None,
            log: false,
            prefix: String::new(),
            suffix: String::new(),
            show_value: true,
            width: None,
            value_width: size::VALUE_W,
            formatter: None,
            parser: None,
        }
    }
    /// Double-clicking the slider resets it to `v`.
    pub fn default_value(mut self, v: N) -> Self {
        self.default = Some(v.to_f64());
        self
    }
    /// Signed parameter: fill from 0 (or the middle of the range when 0 is outside it).
    pub fn bipolar(mut self) -> Self {
        let (a, b) = (self.range.start().to_f64(), self.range.end().to_f64());
        self.origin = Some(if a <= 0.0 && 0.0 <= b { 0.0 } else { (a + b) / 2.0 });
        self
    }
    /// Fill from `v` (drawn with a centre tick) instead of from the left end.
    pub fn origin(mut self, v: N) -> Self {
        self.origin = Some(v.to_f64());
        self
    }
    pub fn step_by(mut self, step: f64) -> Self {
        self.step = (step > 0.0).then_some(step);
        self
    }
    pub fn fixed_decimals(mut self, n: usize) -> Self {
        self.decimals = Some(n);
        self
    }
    pub fn logarithmic(mut self, log: bool) -> Self {
        self.log = log;
        self
    }
    #[allow(dead_code)] // egui::Slider compatibility.
    pub fn prefix(mut self, s: impl ToString) -> Self {
        self.prefix = s.to_string();
        self
    }
    pub fn suffix(mut self, s: impl ToString) -> Self {
        self.suffix = s.to_string();
        self
    }
    #[allow(dead_code)] // egui::Slider compatibility.
    pub fn show_value(mut self, show: bool) -> Self {
        self.show_value = show;
        self
    }
    /// Rail width in points (the value box comes on top of it).
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    /// Width of the value box (default 64 pt).
    pub fn value_width(mut self, w: f32) -> Self {
        self.value_width = w;
        self
    }
    /// Accepted for `egui::Slider` compatibility; this slider always clamps.
    #[allow(dead_code)] // egui::Slider compatibility.
    pub fn clamping(self, _c: egui::SliderClamping) -> Self {
        self
    }
    pub fn custom_formatter(mut self, f: impl 'a + Fn(f64, RangeInclusive<usize>) -> String) -> Self {
        self.formatter = Some(Box::new(f));
        self
    }
    pub fn custom_parser(mut self, f: impl 'a + Fn(&str) -> Option<f64>) -> Self {
        self.parser = Some(Box::new(f));
        self
    }

    fn round(&self, v: f64, rail: &Rail, t: f32) -> f64 {
        let v = if let Some(step) = self.step {
            rail.min + ((v - rail.min) / step).round() * step
        } else if let Some(d) = self.decimals {
            let m = 10f64.powi(d as i32);
            (v * m).round() / m
        } else if N::INTEGRAL {
            v.round()
        } else {
            // Round to what one point of rail can resolve, so dragging gives tidy numbers.
            let px = (rail.x1 - rail.x0).max(1.0);
            let dv = (rail.v_of(t + 1.0 / px) - rail.v_of(t)).abs().max(1e-9);
            let d = (-dv.log10()).ceil().clamp(0.0, 6.0) as i32;
            let m = 10f64.powi(d);
            (v * m).round() / m
        };
        let v = if N::INTEGRAL { v.round() } else { v };
        v.clamp(rail.min, rail.max)
    }

    fn key_step(&self, rail: &Rail) -> f64 {
        self.step.unwrap_or(if N::INTEGRAL { 1.0 } else if let Some(d) = self.decimals { 10f64.powi(-(d as i32)).max((rail.max - rail.min) / 100.0) } else { (rail.max - rail.min) / 100.0 })
    }
}

impl<N: Numeric> egui::Widget for Slider<'_, N> {
    fn ui(self, ui: &mut Ui) -> Response {
        // One allocation for the rail and the value box: in a `Grid` every widget
        // added directly takes the next column, which pushed the value box into a
        // third column past the edge of the card.
        ui.horizontal(|ui| self.paint(ui)).inner
    }
}

impl<N: Numeric> Slider<'_, N> {
    fn paint(self, ui: &mut Ui) -> Response {
        let p = theme::palette(ui.ctx());
        let (min, max) = (self.range.start().to_f64(), self.range.end().to_f64());
        let (min, max) = (min.min(max), min.max(max));
        // Without an explicit width the rail takes `slider_width`, shrunk so the rail
        // and its value box never run past the available width.
        let value_room = if self.show_value { self.value_width + 4.0 + ui.spacing().item_spacing.x } else { 0.0 };
        let rail_w = self.width.unwrap_or_else(|| ui.spacing().slider_width.min(ui.available_width() - value_room)).max(40.0);
        let h = ui.spacing().interact_size.y.max(20.0);
        let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(rail_w, h), Sense::click_and_drag());
        const KNOB_R: f32 = 7.0;
        let rail = Rail { x0: rect.left() + KNOB_R, x1: rect.right() - KNOB_R, min, max, log: self.log };
        let old = self.value.to_f64();
        let mut v = old;

        if resp.double_clicked() {
            if let Some(d) = self.default {
                v = d;
            }
        } else if let Some(pos) = resp.interact_pointer_pos() {
            if resp.is_pointer_button_down_on() || resp.dragged() {
                let t = (pos.x - rail.x0) / (rail.x1 - rail.x0).max(1.0);
                v = self.round(rail.v_of(t), &rail, t);
            }
        }
        if resp.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
            let step = self.key_step(&rail);
            let (dec, inc, pg_dn, pg_up, home, end) = ui.input(|i| {
                (
                    i.num_presses(egui::Key::ArrowLeft) + i.num_presses(egui::Key::ArrowDown),
                    i.num_presses(egui::Key::ArrowRight) + i.num_presses(egui::Key::ArrowUp),
                    i.num_presses(egui::Key::PageDown),
                    i.num_presses(egui::Key::PageUp),
                    i.key_pressed(egui::Key::Home),
                    i.key_pressed(egui::Key::End),
                )
            });
            let delta = (inc as f64 - dec as f64) * step + (pg_up as f64 - pg_dn as f64) * step * 10.0;
            if delta != 0.0 {
                v = (v + delta).clamp(min, max);
                if N::INTEGRAL {
                    v = v.round();
                }
            }
            if home {
                v = min;
            }
            if end {
                v = max;
            }
        }
        if v != old {
            *self.value = N::from_f64(v);
            resp.mark_changed();
        }
        let shown = self.value.to_f64();
        resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), shown, ""));

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let cy = rect.center().y;
            let rail_rect = Rect::from_min_max(egui::pos2(rect.left(), cy - 2.0), egui::pos2(rect.right(), cy + 2.0));
            let track = if p.dark { mix(p.border, p.muted, 0.18) } else { p.border };
            painter.rect_filled(rail_rect, CornerRadius::same(2), track);
            let fill = if p.dark { p.accent } else { p.accent_fill };
            let kx = rail.x_of(shown);
            let from = match self.origin {
                Some(o) => rail.x_of(o),
                None => rail_rect.left(),
            };
            let (a, b) = (from.min(kx), from.max(kx));
            if b - a > 0.5 {
                painter.rect_filled(Rect::from_min_max(egui::pos2(a, rail_rect.top()), egui::pos2(b, rail_rect.bottom())), CornerRadius::same(2), fill);
            }
            if self.origin.is_some() {
                painter.line_segment([egui::pos2(from, cy - 5.0), egui::pos2(from, cy + 5.0)], Stroke::new(1.0, p.muted));
            }
            let hot = resp.hovered() || resp.dragged() || resp.has_focus();
            let r = KNOB_R + ui.ctx().animate_bool_with_time(resp.id.with("knob"), hot, 0.1) * 1.0;
            let c = egui::pos2(kx, cy);
            let knob = Rect::from_center_size(c, Vec2::splat(2.0 * r));
            let shadow = egui::Shadow { offset: [0, 1], blur: 4, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 50 }) };
            painter.add(shadow.as_shape(knob, CornerRadius::same(r.round() as u8)));
            painter.circle(c, r, Color32::WHITE, Stroke::new(1.0, if p.dark { Color32::from_black_alpha(60) } else { p.border }));
            focus_ring_circle(ui, &resp, c, r);
        }
        let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);

        if self.show_value {
            ui.add_space(4.0);
            let speed = if N::INTEGRAL { ((max - min) / 300.0).max(0.25) } else { (max - min) / 300.0 };
            let mut dv = egui::DragValue::new(self.value).range(self.range.clone()).speed(speed).prefix(self.prefix).suffix(self.suffix);
            if let Some(d) = self.decimals {
                dv = dv.fixed_decimals(d);
            }
            if let Some(f) = self.formatter {
                dv = dv.custom_formatter(move |v, r| f(v, r));
            }
            if let Some(f) = self.parser {
                dv = dv.custom_parser(move |s| f(s));
            }
            let vr = value_box_w(ui, self.value_width, dv);
            if vr.changed() {
                resp.mark_changed();
            }
            resp = resp.union(vr);
        }
        resp
    }
}

/// A number field: fixed 64 x 24 pt box, value right-aligned, in the text-field
/// look. Wrap any `egui::DragValue`:
/// `widgets::value_box(ui, egui::DragValue::new(&mut w).range(1..=60000).suffix(" px"))`.
pub fn value_box(ui: &mut Ui, dv: egui::DragValue<'_>) -> Response {
    value_box_w(ui, size::VALUE_W, dv)
}

/// [`value_box`] with a custom width (e.g. 80 for "60000 px").
pub fn value_box_w(ui: &mut Ui, w: f32, dv: egui::DragValue<'_>) -> Response {
    let h = size::COMPACT;
    ui.scope(|ui| {
        let bg = ui.visuals().text_edit_bg_color();
        let border = ui.visuals().widgets.inactive.bg_stroke;
        let hover_border = ui.visuals().widgets.hovered.bg_stroke;
        let wv = &mut ui.visuals_mut().widgets;
        for v in [&mut wv.inactive, &mut wv.hovered, &mut wv.active] {
            v.weak_bg_fill = bg;
            v.bg_fill = bg;
            v.expansion = 0.0;
        }
        wv.inactive.bg_stroke = border;
        wv.hovered.bg_stroke = hover_border;
        ui.spacing_mut().button_padding.x = 6.0;
        // The layout's main alignment right-aligns the number inside the box.
        ui.allocate_ui_with_layout(Vec2::new(w, h), Layout::right_to_left(Align::Center).with_main_align(Align::Max), |ui| ui.add(dv.min_size(Vec2::new(w, h)))).inner
    })
    .inner
}

// ====================================================================== checkbox / radio

fn choice_layout(ui: &mut Ui, text: WidgetText) -> (Rect, Response, Option<std::sync::Arc<egui::Galley>>) {
    let icon = 16.0;
    let gap = 8.0;
    let wrap_w = (ui.available_width() - icon - gap).max(40.0);
    let galley = (!text.is_empty()).then(|| text.into_galley(ui, None, wrap_w, egui::TextStyle::Body));
    let text_size = galley.as_ref().map_or(Vec2::ZERO, |g| g.size());
    let w = icon + if galley.is_some() { gap + text_size.x } else { 0.0 };
    let h = ui.spacing().interact_size.y.max(text_size.y + 4.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    (rect, resp, galley)
}

fn paint_choice_text(ui: &Ui, rect: Rect, galley: Option<std::sync::Arc<egui::Galley>>, p: &Palette) {
    if let Some(g) = galley {
        let pos = egui::pos2(rect.left() + 24.0, rect.center().y - g.size().y / 2.0);
        ui.painter().galley(pos, g, p.text);
    }
}

/// Checkbox: 16 pt box, radius 4. Off = 1.5 pt muted border (text on hover);
/// on = accent fill with a 2 pt check in `on_accent`. Drop-in for `ui.checkbox`.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<WidgetText>) -> Response {
    let p = theme::palette(ui.ctx());
    let text: WidgetText = text.into();
    let label = text.text().to_string();
    let (rect, mut resp, galley) = choice_layout(ui, text);
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let on = *checked;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), on, &label));
    if ui.is_rect_visible(rect) {
        let b = Rect::from_center_size(egui::pos2(rect.left() + 8.0, rect.center().y), Vec2::splat(16.0));
        let painter = ui.painter();
        let cr = CornerRadius::same(radius::SMALL);
        if on {
            let fill = if resp.hovered() { mix(p.accent_fill, theme::text_on(p.accent_fill), 0.1) } else { p.accent_fill };
            painter.rect_filled(b, cr, fill);
            let s = b.shrink(4.0);
            painter.add(egui::Shape::line(
                vec![egui::pos2(s.left(), s.center().y + 0.5), egui::pos2(s.left() + s.width() * 0.38, s.bottom() - 0.5), egui::pos2(s.right(), s.top() + 1.0)],
                Stroke::new(2.0, p.on_accent),
            ));
        } else {
            let border = if resp.hovered() { p.text } else { p.muted };
            painter.rect_filled(b, cr, if resp.is_pointer_button_down_on() { p.hover } else { Color32::TRANSPARENT });
            painter.rect_stroke(b, cr, Stroke::new(1.5, border), StrokeKind::Inside);
        }
        focus_ring(ui, &resp, b, radius::SMALL);
        paint_choice_text(ui, rect, galley, &p);
    }
    resp
}

/// Radio button: 16 pt circle; selected = accent fill with a 6 pt `on_accent` dot.
/// Drop-in for `ui.radio`.
pub fn radio(ui: &mut Ui, selected: bool, text: impl Into<WidgetText>) -> Response {
    let p = theme::palette(ui.ctx());
    let text: WidgetText = text.into();
    let label = text.text().to_string();
    let (rect, resp, galley) = choice_layout(ui, text);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, &label));
    if ui.is_rect_visible(rect) {
        let c = egui::pos2(rect.left() + 8.0, rect.center().y);
        let painter = ui.painter();
        if selected {
            let fill = if resp.hovered() { mix(p.accent_fill, theme::text_on(p.accent_fill), 0.1) } else { p.accent_fill };
            painter.circle_filled(c, 8.0, fill);
            painter.circle_filled(c, 3.0, p.on_accent);
        } else {
            let border = if resp.hovered() { p.text } else { p.muted };
            painter.circle(c, 7.25, if resp.is_pointer_button_down_on() { p.hover } else { Color32::TRANSPARENT }, Stroke::new(1.5, border));
        }
        focus_ring_circle(ui, &resp, c, 8.0);
        paint_choice_text(ui, rect, galley, &p);
    }
    resp
}

/// Radio button that sets `*current = alt` when clicked. Drop-in for `ui.radio_value`.
pub fn radio_value<T: PartialEq>(ui: &mut Ui, current: &mut T, alt: T, text: impl Into<WidgetText>) -> Response {
    let mut resp = radio(ui, *current == alt, text);
    if resp.clicked() && *current != alt {
        *current = alt;
        resp.mark_changed();
    }
    resp
}

// ====================================================================== segmented

/// Segmented control: one 28 pt control with equal-width segments in a recessed
/// track; the selected segment is raised. Returns true when the selection changed.
/// Use a combo instead when there are more than about five options. Narrow
/// space shrinks the segments (labels clip) instead of wrapping.
pub fn segmented(ui: &mut Ui, selected: &mut usize, labels: &[&str]) -> bool {
    let p = theme::palette(ui.ctx());
    let n = labels.len().max(1);
    let font = text::body();
    let galleys: Vec<_> = labels.iter().map(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), p.text)).collect();
    let natural = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 24.0;
    let inset = 2.0;
    let avail = ui.available_width();
    let seg_w = if natural * n as f32 + 2.0 * inset > avail { ((avail - 2.0 * inset) / n as f32).max(32.0) } else { natural };
    let (rect, whole) = ui.allocate_exact_size(Vec2::new(seg_w * n as f32 + 2.0 * inset, size::CONTROL), Sense::hover());
    let id = whole.id;
    let mut changed = false;
    let mut hovered = None;
    for i in 0..n {
        let r = Rect::from_min_size(egui::pos2(rect.left() + inset + i as f32 * seg_w, rect.top() + inset), Vec2::new(seg_w, rect.height() - 2.0 * inset));
        let resp = ui.interact(r, id.with(i), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let sel = *selected == i;
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), sel, labels.get(i).copied().unwrap_or("")));
        if resp.hovered() {
            hovered = Some(i);
        }
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        focus_ring(ui, &resp, r, radius::SMALL);
    }
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let track = if p.dark { Color32::from_black_alpha(80) } else { Color32::from_black_alpha(14) };
        painter.rect_filled(rect, CornerRadius::same(radius::CONTROL), track);
        let target = rect.left() + inset + (*selected).min(n - 1) as f32 * seg_w;
        let x = ui.ctx().animate_value_with_time(id.with("x"), target, 0.12);
        let sel_rect = Rect::from_min_size(egui::pos2(x, rect.top() + inset), Vec2::new(seg_w, rect.height() - 2.0 * inset));
        if let Some(h) = hovered.filter(|h| *h != *selected) {
            let hr = Rect::from_min_size(egui::pos2(rect.left() + inset + h as f32 * seg_w, rect.top() + inset), sel_rect.size());
            painter.rect_filled(hr, CornerRadius::same(radius::SMALL), if p.dark { Color32::from_white_alpha(8) } else { Color32::from_black_alpha(8) });
        }
        // An index past the end selects nothing (the value is set elsewhere, e.g. a
        // combo next to the control).
        if *selected < n {
            let raised = if p.dark { Color32::from_rgb(62, 66, 75) } else { Color32::WHITE };
            let sh = egui::Shadow { offset: [0, 1], blur: 3, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) };
            painter.add(sh.as_shape(sel_rect, CornerRadius::same(radius::SMALL)));
            painter.rect_filled(sel_rect, CornerRadius::same(radius::SMALL), raised);
            if !p.dark {
                painter.rect_stroke(sel_rect, CornerRadius::same(radius::SMALL), Stroke::new(1.0, p.border), StrokeKind::Inside);
            }
        }
        for (i, g) in galleys.into_iter().enumerate() {
            let r = Rect::from_min_size(egui::pos2(rect.left() + inset + i as f32 * seg_w, rect.top() + inset), sel_rect.size());
            let color = if i == *selected || hovered == Some(i) { p.text } else { p.muted };
            let pos = egui::pos2((r.center().x - g.size().x / 2.0).max(r.left() + 4.0), r.center().y - g.size().y / 2.0);
            painter.with_clip_rect(r.shrink2(Vec2::new(4.0, 0.0)).intersect(ui.clip_rect())).galley(pos, g, color);
        }
    }
    changed
}

/// The width [`segmented`] takes when it has room for every label: equal
/// segments as wide as the widest label plus 24 pt, in a 2 pt inset track.
pub fn segmented_width(ui: &Ui, labels: &[&str]) -> f32 {
    let widest = labels.iter().map(|l| ui.painter().layout_no_wrap(l.to_string(), text::body(), Color32::WHITE).size().x).fold(0.0, f32::max);
    (widest + 24.0) * labels.len().max(1) as f32 + 4.0
}

/// [`segmented`] over values: `options` pairs each value with its label.
pub fn segmented_value<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut idx = options.iter().position(|(v, _)| *v == *value).unwrap_or(usize::MAX);
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    if segmented(ui, &mut idx, &labels) {
        if let Some((v, _)) = options.get(idx) {
            *value = *v;
            return true;
        }
    }
    false
}

/// [`segmented`] with a tooltip per segment (needed when the labels are icons).
/// `tips` pairs with `labels`; an empty tip shows none.
pub fn segmented_with_tips(ui: &mut Ui, selected: &mut usize, labels: &[&str], tips: &[&str]) -> bool {
    let r = ui.scope(|ui| segmented(ui, selected, labels));
    let rect = r.response.rect;
    let seg = (rect.width() - 4.0) / labels.len().max(1) as f32;
    for (i, tip) in tips.iter().enumerate().filter(|(_, t)| !t.is_empty()) {
        let sr = Rect::from_min_size(egui::pos2(rect.left() + 2.0 + i as f32 * seg, rect.top()), Vec2::new(seg, rect.height()));
        // Hover-only, so it shows the tip without taking the segment's clicks.
        ui.interact(sr, r.response.id.with(("tip", i)), Sense::hover()).on_hover_text(*tip);
    }
    r.inner
}

// ====================================================================== carets

/// Paint a Phosphor caret glyph centred on `center`, rotated by `angle` radians
/// (0 = pointing right).
fn paint_caret(painter: &egui::Painter, center: Pos2, angle: f32, size: f32, color: Color32) {
    let galley = painter.layout_no_wrap(I::CARET_RIGHT.to_string(), FontId::proportional(size), color);
    let half = galley.size() / 2.0;
    let (s, c) = angle.sin_cos();
    let rotated = Vec2::new(half.x * c - half.y * s, half.x * s + half.y * c);
    painter.add(egui::epaint::TextShape::new(center - rotated, galley, color).with_angle(angle));
}

/// `ComboBox::icon` painter: a 12 pt muted caret instead of egui's filled triangle.
/// Usually reached through [`combo`].
pub fn combo_caret(ui: &Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, _open: bool) {
    let p = theme::palette(ui.ctx());
    let color = if visuals.fg_stroke.width > 1.0 { p.text } else { p.muted };
    paint_caret(ui.painter(), rect.center(), std::f32::consts::FRAC_PI_2, size::ICON_CARET, color);
}

/// `ComboBox::from_id_salt(id)` with Lumen's caret. Use it for every combo box.
pub fn combo(id_salt: impl egui::AsIdSalt) -> egui::ComboBox<'static> {
    egui::ComboBox::from_id_salt(id_salt).icon(combo_caret)
}

/// `CollapsingHeader::icon` painter: a 12 pt muted caret that rotates from right
/// to down as the header opens.
/// `egui::CollapsingHeader::new("Advanced").icon(widgets::collapse_caret)`.
#[allow(dead_code)] // For the analysis panel and other collapsing headers.
pub fn collapse_caret(ui: &mut Ui, openness: f32, response: &Response) {
    let p = theme::palette(ui.ctx());
    let color = if response.hovered() { p.text } else { p.muted };
    paint_caret(ui.painter(), response.rect.center(), openness * std::f32::consts::FRAC_PI_2, size::ICON_CARET, color);
}

// ====================================================================== menus

fn menu_row(ui: &mut Ui, icon: &str, icon_color: Option<Color32>, label: &str, right: &str) -> Response {
    let p = theme::palette(ui.ctx());
    let label_g = ui.painter().layout_no_wrap(label.to_string(), text::body(), p.text);
    let right_g = (!right.is_empty()).then(|| ui.painter().layout_no_wrap(right.to_string(), text::small(), p.faint));
    let right_w = right_g.as_ref().map_or(0.0, |g| g.size().x + 24.0);
    let want = 32.0 + label_g.size().x + right_w + 12.0;
    // Like a button in a justified menu: the menu grows to its widest row and every
    // row then fills that width.
    let resp = ui.allocate_response(Vec2::new(want, size::MENU_ROW), Sense::click());
    let rect = resp.rect;
    if ui.is_rect_visible(rect) {
        let hot = resp.hovered() || resp.has_focus();
        let painter = ui.painter();
        if hot {
            painter.rect_filled(rect, CornerRadius::same(radius::CONTROL), p.hover);
        }
        let enabled = ui.is_enabled();
        let ic = icon_color.unwrap_or(if hot && enabled { p.text } else { p.muted });
        if !icon.is_empty() {
            painter.text(egui::pos2(rect.left() + 16.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(size::ICON), ic);
        }
        painter.galley(egui::pos2(rect.left() + 32.0, rect.center().y - label_g.size().y / 2.0), label_g, p.text);
        let x = rect.right() - 10.0;
        if let Some(g) = right_g {
            painter.galley(egui::pos2(x - g.size().x, rect.center().y - g.size().y / 2.0), g, p.faint);
        }
    }
    resp
}

/// A 28 pt menu row: 14 pt icon (centred), label, shortcut right-aligned in faint
/// 11.5 pt. Close the menu yourself on click (`ui.close()`).
pub fn menu_item(ui: &mut Ui, icon: &str, label: &str, shortcut: &str) -> Response {
    menu_row(ui, icon, None, label, shortcut)
}

/// A menu row for an on/off setting: shows an accent check mark in the icon column
/// while on (instead of "Toggle ..." labels).
pub fn menu_toggle(ui: &mut Ui, on: bool, label: &str, shortcut: &str) -> Response {
    let p = theme::palette(ui.ctx());
    menu_row(ui, if on { I::CHECK } else { "" }, Some(p.accent_text), label, shortcut)
}

/// [`menu_toggle`] for a command that has an icon: the icon column shows the
/// command's icon while off and the accent check mark while on, so a menu
/// mixing commands and settings has no empty icon slots.
pub fn menu_check(ui: &mut Ui, on: bool, icon: &str, label: &str, shortcut: &str) -> Response {
    let p = theme::palette(ui.ctx());
    if on {
        menu_row(ui, I::CHECK, Some(p.accent_text), label, shortcut)
    } else {
        menu_row(ui, icon, None, label, shortcut)
    }
}

/// A menu row that opens a submenu (caret on the right), aligned with [`menu_item`].
pub fn submenu<R>(ui: &mut Ui, icon: &str, label: &str, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    use egui::AtomExt as _;
    let p = theme::palette(ui.ctx());
    // 9 pt padding + a 14 pt icon + a 9 pt gap puts the icon centre at 16 and the
    // label at 32, as in `menu_row`.
    let icon = RichText::new(icon).size(size::ICON).color(p.muted).atom_size(Vec2::new(14.0, 20.0));
    let caret = RichText::new(I::CARET_RIGHT).size(size::ICON_CARET).color(p.muted);
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::new(9.0, 0.0);
        let button = egui::Button::new((icon, RichText::new(label), egui::Atom::grow(), caret)).gap(9.0).min_size(Vec2::new(0.0, size::MENU_ROW));
        egui::containers::menu::SubMenuButton::from_button(button).ui(ui, add).1.map(|r| r.inner)
    })
    .inner
}

// ====================================================================== keycaps

fn split_shortcut(s: &str) -> Vec<Vec<String>> {
    s.split(" / ")
        .filter(|g| !g.trim().is_empty())
        .map(|g| {
            let mut keys = Vec::new();
            let mut rest = g.trim();
            for m in ["Ctrl+", "Alt+", "Shift+"] {
                if let Some(r) = rest.strip_prefix(m) {
                    keys.push(m.trim_end_matches('+').to_string());
                    rest = r;
                }
            }
            if !rest.is_empty() {
                keys.push(rest.to_string());
            }
            keys
        })
        .collect()
}

fn keycap_colors(p: &Palette) -> (Color32, Color32) {
    (if p.dark { mix(p.raised, p.text, 0.07) } else { p.faint_bg }, p.border)
}

/// One keycap chip ("Ctrl", "K"): 20 pt tall, 11.5 pt semibold muted text,
/// raised fill, 1 pt border, radius 4.
pub fn keycap(ui: &mut Ui, p: &Palette, key: &str) -> Response {
    let g = ui.painter().layout_no_wrap(key.to_string(), theme::semibold(text::SMALL), p.muted);
    let size = Vec2::new((g.size().x + 12.0).max(20.0), 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let (fill, border) = keycap_colors(p);
        ui.painter().rect(rect, CornerRadius::same(radius::SMALL), fill, Stroke::new(1.0, border), StrokeKind::Inside);
        ui.painter().galley(rect.center() - g.size() / 2.0, g, p.muted);
    }
    resp
}

/// A shortcut as keycaps: "Ctrl+Shift+K / F2" becomes [Ctrl]+[Shift]+[K] or [F2].
pub fn shortcut_keys(ui: &mut Ui, p: &Palette, shortcut: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (gi, group) in split_shortcut(shortcut).iter().enumerate() {
            if gi > 0 {
                ui.label(RichText::new("or").size(text::SMALL).color(p.faint));
            }
            for (ki, k) in group.iter().enumerate() {
                if ki > 0 {
                    ui.label(RichText::new("+").size(text::SMALL).color(p.faint));
                }
                keycap(ui, p, k);
            }
        }
    });
}

/// Width [`paint_shortcut_keys`] needs for `shortcut`.
pub fn shortcut_keys_width(painter: &egui::Painter, shortcut: &str) -> f32 {
    let w = |t: &str, f: FontId| painter.layout_no_wrap(t.to_string(), f, Color32::WHITE).size().x;
    let mut total = 0.0;
    for (gi, group) in split_shortcut(shortcut).iter().enumerate() {
        if gi > 0 {
            total += 12.0 + w("or", FontId::proportional(text::SMALL));
        }
        for (ki, k) in group.iter().enumerate() {
            if ki > 0 {
                total += 6.0 + w("+", FontId::proportional(text::SMALL));
            }
            total += (w(k, theme::semibold(text::SMALL)) + 12.0).max(20.0);
        }
    }
    total
}

/// Paint `shortcut` as keycaps ending at `right_center` (for custom-painted rows such
/// as the command palette). Returns the width used.
pub fn paint_shortcut_keys(painter: &egui::Painter, p: &Palette, right_center: Pos2, shortcut: &str) -> f32 {
    let (fill, border) = keycap_colors(p);
    let mut x = right_center.x;
    let groups = split_shortcut(shortcut);
    let gap = 3.0;
    for (gi, group) in groups.iter().enumerate().rev() {
        for (ki, k) in group.iter().enumerate().rev() {
            let g = painter.layout_no_wrap(k.clone(), theme::semibold(text::SMALL), p.muted);
            let w = (g.size().x + 12.0).max(20.0);
            let rect = Rect::from_min_size(egui::pos2(x - w, right_center.y - 10.0), Vec2::new(w, 20.0));
            painter.rect(rect, CornerRadius::same(radius::SMALL), fill, Stroke::new(1.0, border), StrokeKind::Inside);
            painter.galley(rect.center() - g.size() / 2.0, g, p.muted);
            x -= w;
            if ki > 0 {
                let plus = painter.layout_no_wrap("+".into(), FontId::proportional(text::SMALL), p.faint);
                x -= gap;
                painter.galley(egui::pos2(x - plus.size().x, right_center.y - plus.size().y / 2.0), plus.clone(), p.faint);
                x -= plus.size().x + gap;
            }
        }
        if gi > 0 {
            let or = painter.layout_no_wrap("or".into(), FontId::proportional(text::SMALL), p.faint);
            x -= 6.0;
            painter.galley(egui::pos2(x - or.size().x, right_center.y - or.size().y / 2.0), or.clone(), p.faint);
            x -= or.size().x + 6.0;
        }
    }
    right_center.x - x
}

/// One part of the keys column of a [`shortcut_sheet`] row.
#[derive(Debug, PartialEq)]
enum SheetKey {
    /// A keycap ("Ctrl", "K", "Wheel").
    Cap(String),
    /// "+" between the keys of one chord.
    Plus,
    /// A separator between alternatives ("/", "or") or a range ("-").
    Sep(String),
}

/// Splits a free-form keys text ("Ctrl+Z  /  Ctrl+Y", "0 - 5", "Double-click
/// or F", "Left Right Up Down") into keycaps and separators. Words are split
/// at ASCII spaces only, so a no-break space keeps "Wheel down" on one cap.
/// "/" and "-" between two keys are separators, elsewhere they are keys.
fn sheet_keys(s: &str) -> Vec<SheetKey> {
    let words: Vec<&str> = s.split(' ').filter(|w| !w.is_empty()).collect();
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let after_key = matches!(out.last(), Some(SheetKey::Cap(_)));
        let more = i + 1 < words.len();
        if (*w == "/" || *w == "-" || *w == "or") && after_key && more {
            out.push(SheetKey::Sep(w.to_string()));
            continue;
        }
        let mut rest = *w;
        for m in ["Ctrl+", "Alt+", "Shift+"] {
            if rest.len() > m.len() {
                if let Some(r) = rest.strip_prefix(m) {
                    out.push(SheetKey::Cap(m.trim_end_matches('+').to_string()));
                    out.push(SheetKey::Plus);
                    rest = r;
                }
            }
        }
        out.push(SheetKey::Cap(rest.to_string()));
    }
    out
}

/// Lays out (and with `paint`, paints) a keys column left-aligned at
/// `left_center` as keycaps; returns its width.
fn paint_sheet_keys(painter: &egui::Painter, p: &Palette, left_center: Pos2, keys: &[SheetKey], paint: bool) -> f32 {
    let (fill, border) = keycap_colors(p);
    let mut x = left_center.x;
    for (i, k) in keys.iter().enumerate() {
        if i > 0 {
            x += 4.0;
        }
        match k {
            SheetKey::Cap(t) => {
                let g = painter.layout_no_wrap(t.clone(), theme::semibold(text::SMALL), p.text);
                let w = (g.size().x + 12.0).max(20.0);
                if paint {
                    let rect = Rect::from_min_size(egui::pos2(x, left_center.y - 10.0), Vec2::new(w, 20.0));
                    painter.rect(rect, CornerRadius::same(radius::SMALL), fill, Stroke::new(1.0, border), StrokeKind::Inside);
                    painter.galley(rect.center() - g.size() / 2.0, g, p.text);
                }
                x += w;
            }
            SheetKey::Plus | SheetKey::Sep(_) => {
                let t = if let SheetKey::Sep(s) = k { s.as_str() } else { "+" };
                let g = painter.layout_no_wrap(t.to_string(), FontId::proportional(text::SMALL), p.faint);
                let w = g.size().x;
                if paint {
                    painter.galley(egui::pos2(x, left_center.y - g.size().y / 2.0), g, p.faint);
                }
                x += w;
            }
        }
    }
    x - left_center.x
}

/// A shortcuts sheet (Compare's and the slideshow's ? help) centred on
/// `area`: a title and rows of keys (as keycaps) and what they do, on an
/// opaque raised card with the window shadow over a scrim, on the foreground
/// layer. Two columns when one would not fit the height.
pub fn shortcut_sheet(ctx: &egui::Context, p: &Palette, area: Rect, title: &str, rows: &[(String, String)]) {
    const PAD: f32 = 22.0;
    const TOP: f32 = 58.0;
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("lumen-shortcut-sheet"))).with_clip_rect(area);
    let keys: Vec<Vec<SheetKey>> = rows.iter().map(|(k, _)| sheet_keys(k)).collect();
    let key_w = keys.iter().map(|k| paint_sheet_keys(&painter, p, Pos2::ZERO, k, false)).fold(0.0, f32::max).clamp(80.0, 280.0);
    let font = text::body();
    let text_w = rows.iter().map(|(_, v)| painter.layout_no_wrap(v.clone(), font.clone(), p.text).size().x).fold(0.0, f32::max);
    let col_w = PAD + key_w + 20.0 + text_w + PAD;
    let one_col_h = TOP + rows.len() as f32 * 28.0 + 14.0;
    let cols = if one_col_h > area.height() - 24.0 && 2.0 * col_w <= area.width() - 24.0 { 2 } else { 1 };
    let per_col = rows.len().div_ceil(cols).max(1);
    // Rows close up (down to 22 pt, keycaps are 20) before the sheet is cut.
    let row_h = ((area.height() - 24.0 - TOP - 14.0) / per_col as f32).clamp(22.0, 28.0);
    let size = Vec2::new(col_w * cols as f32, TOP + per_col as f32 * row_h + 14.0).min(area.size() - Vec2::splat(16.0));
    let r = Rect::from_center_size(area.center(), size);
    let cr = CornerRadius::same(radius::WINDOW);
    painter.rect_filled(area, CornerRadius::ZERO, theme::scrim(p));
    painter.add(theme::window_shadow(p).as_shape(r, cr));
    painter.rect(r, cr, p.raised, Stroke::new(1.0, p.border), StrokeKind::Inside);
    let painter = painter.with_clip_rect(r.intersect(area));
    painter.text(r.min + Vec2::new(PAD, 30.0), Align2::LEFT_CENTER, title, text::title(), p.text);
    for (i, ((_, v), k)) in rows.iter().zip(&keys).enumerate() {
        let x = r.min.x + (i / per_col) as f32 * col_w;
        let y = r.min.y + TOP + (i % per_col) as f32 * row_h + row_h / 2.0;
        paint_sheet_keys(&painter, p, Pos2::new(x + PAD, y), k, true);
        painter.text(Pos2::new(x + PAD + key_w + 20.0, y), Align2::LEFT_CENTER, v, font.clone(), p.text);
    }
}

// ====================================================================== windows

/// Builder for a tool / settings window with Lumen's chrome: a 40 pt title row
/// (left-aligned 15 pt semibold title, 28 pt close button), no title band, radius 12,
/// the window shadow, a 20 pt body margin, sized to at most 960 x 720 (and 64 pt
/// less than the app window) and centred when it opens. Drag the title row to move it.
///
/// ```ignore
/// widgets::app_window("batch-convert", "Batch convert & resize")
///     .open(&mut open)
///     .default_size(780.0, 680.0)
///     .min_size(520.0, 360.0)
///     .show(ctx, |ui| { ... });
/// ```
/// Resizable windows fill their body (use `batch::window_body` for an exact-size
/// body with a pinned footer); fixed-width windows set [`AppWindow::width`].
pub struct AppWindow<'a> {
    id: Id,
    title: String,
    open: Option<&'a mut bool>,
    default_size: Option<Vec2>,
    min_size: Option<Vec2>,
    fixed_size: Option<Vec2>,
    width: Option<f32>,
    resizable: bool,
    anchored: bool,
    body_margin: Margin,
    fill: Option<Color32>,
}

/// Start an [`AppWindow`]. `id_salt` must be stable; `title` is plain text (no icon).
pub fn app_window<'a>(id_salt: impl std::hash::Hash + std::fmt::Debug, title: impl Into<String>) -> AppWindow<'a> {
    AppWindow {
        id: Id::unique(("app-window", id_salt)),
        title: title.into(),
        open: None,
        default_size: None,
        min_size: None,
        fixed_size: None,
        width: None,
        resizable: false,
        anchored: false,
        body_margin: Margin { left: theme::space::WINDOW, right: theme::space::WINDOW, top: 2, bottom: 16 },
        fill: None,
    }
}

impl<'a> AppWindow<'a> {
    /// The close button sets this to false.
    pub fn open(mut self, open: &'a mut bool) -> Self {
        self.open = Some(open);
        self
    }
    /// Resizable window with this initial size (capped to the screen).
    pub fn default_size(mut self, w: f32, h: f32) -> Self {
        self.default_size = Some(Vec2::new(w, h));
        self.resizable = true;
        self
    }
    pub fn min_size(mut self, w: f32, h: f32) -> Self {
        self.min_size = Some(Vec2::new(w, h));
        self
    }
    /// Exact size every frame (still capped to the screen); not resizable.
    pub fn fixed_size(mut self, size: Vec2) -> Self {
        self.fixed_size = Some(size);
        self.resizable = false;
        self
    }
    /// Auto-height window of this width (About, dialogs-as-windows).
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    /// Keep the window centred on the app window (not movable).
    pub fn anchored(mut self) -> Self {
        self.anchored = true;
        self
    }
    /// Margin around the body (default 20 left / right, 16 bottom).
    pub fn body_margin(mut self, m: Margin) -> Self {
        self.body_margin = m;
        self
    }

    /// Window background (default `raised`; Settings uses `panel` behind its list).
    pub fn fill(mut self, fill: Color32) -> Self {
        self.fill = Some(fill);
        self
    }

    /// The size a window opens at, at most, on the current screen: 960 x 720, and
    /// always [`WINDOW_MARGIN`] less than the app window, so some of the app stays
    /// visible around it at every interface size.
    pub fn cap(ctx: &egui::Context) -> Vec2 {
        Self::max(ctx).min(Vec2::new(960.0, 720.0))
    }

    /// The largest size a window may be resized to.
    fn max(ctx: &egui::Context) -> Vec2 {
        let s = ctx.content_rect().size();
        (s - 2.0 * WINDOW_MARGIN).max(Vec2::new(240.0, 160.0))
    }

    pub fn show<R>(self, ctx: &egui::Context, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let p = theme::palette(ctx);
        let screen = ctx.content_rect();
        let cap = Self::cap(ctx);
        let pos_id = self.id.with("pos");
        let pass = ctx.cumulative_pass_nr();
        // (top-left, pass it was drawn in); a gap in passes means the window was reopened.
        let stored: Option<(Pos2, u64)> = ctx.data(|d| d.get_temp(pos_id));
        let stored = stored.filter(|(_, last)| last + 1 >= pass).map(|(pos, _)| pos);
        let frame = egui::Frame::new()
            .fill(self.fill.unwrap_or(p.raised))
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(radius::WINDOW))
            .shadow(theme::window_shadow(&p))
            .inner_margin(Margin::ZERO);
        let mut win = egui::Window::new(self.title.as_str()).id(self.id).title_bar(false).collapsible(false).frame(frame).constrain(true).scroll(false);
        if let Some(open) = self.open.as_deref() {
            if !*open {
                return None;
            }
        }
        if let Some(fs) = self.fixed_size {
            win = win.fixed_size(fs.min(cap)).resizable(false);
        } else if let Some(ds) = self.default_size {
            let min = self.min_size.unwrap_or(Vec2::new(320.0, 240.0)).min(cap);
            win = win.default_size(ds.min(cap)).min_size(min).max_size(Self::max(ctx)).resizable(true);
        } else {
            win = win.resizable(false);
            if let Some(w) = self.width {
                win = win.default_width(w.min(cap.x));
            }
        }
        if self.anchored {
            win = win.anchor(Align2::CENTER_CENTER, Vec2::ZERO).movable(false);
        } else {
            win = win.movable(false);
            win = match stored {
                Some(pos) => win.pivot(Align2::LEFT_TOP).current_pos(pos),
                None => win.pivot(Align2::CENTER_CENTER).current_pos(screen.center()),
            };
        }
        let mut close = false;
        let mut drag = Vec2::ZERO;
        let title = self.title.clone();
        let fixed_w = if self.resizable || self.fixed_size.is_some() { None } else { self.width.map(|w| w.min(cap.x)) };
        let body_margin = self.body_margin;
        let anchored = self.anchored;
        let r = win.show(ctx, |ui| {
            visible_scrollbars(ui);
            if let Some(w) = fixed_w {
                ui.set_width(w);
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let w = ui.available_width();
            let (head, head_resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), if anchored { Sense::hover() } else { Sense::drag() });
            if head_resp.dragged() {
                drag = head_resp.drag_delta();
            }
            let close_rect = Rect::from_center_size(egui::pos2(head.right() - 8.0 - 14.0, head.center().y + 2.0), Vec2::splat(28.0));
            let close_resp = ui.interact(close_rect, ui.scope_id().with("close"), Sense::click()).on_hover_text("Close");
            close_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close"));
            if close_resp.clicked() {
                close = true;
            }
            let painter = ui.painter();
            let title_clip = Rect::from_min_max(head.min, egui::pos2(close_rect.left() - 8.0, head.max.y));
            painter.with_clip_rect(title_clip.intersect(ui.clip_rect())).text(
                egui::pos2(head.left() + theme::space::WINDOW as f32, head.center().y + 2.0),
                Align2::LEFT_CENTER,
                &title,
                text::title(),
                p.text,
            );
            let hot = close_resp.hovered();
            if hot {
                painter.rect_filled(close_rect, CornerRadius::same(radius::CONTROL), p.hover);
            }
            painter.text(close_rect.center(), Align2::CENTER_CENTER, I::X, FontId::proportional(16.0), if hot { p.text } else { p.muted });
            ui.spacing_mut().item_spacing.y = 4.0;
            egui::Frame::new().inner_margin(body_margin).show(ui, |ui| add(ui)).inner
        });
        if let Some(r) = &r {
            ctx.data_mut(|d| d.insert_temp(pos_id, (r.response.rect.min + drag, pass)));
        }
        if close {
            if let Some(open) = self.open {
                *open = false;
            }
        }
        r.and_then(|r| r.inner)
    }
}

/// App window that windows and dialogs keep free on each side (left / right, top / bottom).
pub const WINDOW_MARGIN: Vec2 = Vec2::new(48.0, 40.0);

/// Scroll bars that show whenever content is clipped: a 4 pt handle that widens to
/// 8 pt on hover, with room reserved so content never runs under it. egui's default
/// floating bars stay invisible until hovered, so a cut-off row looked like a bug.
/// [`app_window`] and [`modal`] bodies use this; call it on other scrolling panels.
pub fn visible_scrollbars(ui: &mut Ui) {
    let s = &mut ui.spacing_mut().scroll;
    s.floating = true;
    s.bar_width = 8.0;
    s.floating_width = 4.0;
    s.floating_allocated_width = 10.0;
    s.bar_inner_margin = 2.0;
    s.foreground_color = true;
    s.dormant_background_opacity = 0.0;
    s.active_background_opacity = 0.0;
    s.interact_background_opacity = 0.3;
    s.dormant_handle_opacity = 0.3;
    s.active_handle_opacity = 0.45;
    s.interact_handle_opacity = 0.7;
}

/// Modal dialog: scrim behind it, raised card with radius 12, the window shadow
/// and a 20 pt margin, `width` points wide. Build the content with [`modal_title`],
/// [`modal_body`] and [`dialog_buttons`]. Esc / Enter handling is up to the caller.
pub fn modal<R>(ctx: &egui::Context, id: Id, width: f32, add: impl FnOnce(&mut Ui) -> R) -> egui::ModalResponse<R> {
    let p = theme::palette(ctx);
    let frame = egui::Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(radius::WINDOW))
        .shadow(theme::window_shadow(&p))
        .inner_margin(Margin::same(theme::space::WINDOW));
    let w = width.min(ctx.content_rect().width() - 2.0 * WINDOW_MARGIN.x).max(200.0);
    egui::Modal::new(id).frame(frame).backdrop_color(theme::scrim(&p)).show(ctx, |ui| {
        visible_scrollbars(ui);
        ui.set_width(w);
        add(ui)
    })
}

/// Dialog title: 15 pt semibold, then an 8 pt gap.
pub fn modal_title(ui: &mut Ui, title: &str) {
    let p = theme::palette(ui.ctx());
    ui.add(egui::Label::new(RichText::new(title).font(text::title()).color(p.text)).wrap());
    ui.add_space(8.0);
}

/// Dialog body text: 13 pt muted, wrapping.
pub fn modal_body(ui: &mut Ui, text: &str) {
    let p = theme::palette(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).color(p.muted)).wrap());
}

// ====================================================================== toasts

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub until: Instant,
    born: Instant,
    /// A button after the text: its label, tooltip and the id [`Toasts::show`]
    /// returns when it is clicked.
    action: Option<(String, String, u64)>,
}

/// How long a toast takes to fade out after its time is up.
const TOAST_FADE_OUT: Duration = Duration::from_millis(200);

/// Opacity of a toast whose time is up at `until` (1 until then, 0 once faded out).
fn toast_fade_out(now: Instant, until: Instant) -> f32 {
    let past = now.saturating_duration_since(until).as_secs_f32();
    (1.0 - past / TOAST_FADE_OUT.as_secs_f32()).clamp(0.0, 1.0)
}

/// Bottom-centre notifications. Use `success` for completed actions ("Path copied"),
/// `info` for neutral news and `error` for failures (shown longer).
#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
    /// Distance of the lowest toast above the bottom of the window (see [`Toasts::set_bottom`]).
    bottom: Option<f32>,
}

impl Toasts {
    /// Keep toasts `pt` points above the bottom of the window, clear of what the
    /// current mode draws there (the status bar, the viewer's floating bar).
    pub fn set_bottom(&mut self, pt: f32) {
        self.bottom = Some(pt);
    }
    pub fn info(&mut self, t: impl Into<String>) {
        self.push(t.into(), ToastKind::Info, 2.5);
    }
    pub fn success(&mut self, t: impl Into<String>) {
        self.push(t.into(), ToastKind::Success, 2.5);
    }
    pub fn error(&mut self, t: impl Into<String>) {
        self.push(t.into(), ToastKind::Error, 6.0);
    }
    /// A success notice with a button (such as Undo): [`Toasts::show`] returns
    /// `id` when it is clicked. It stays a little longer, and while the pointer
    /// is on it.
    pub fn with_action(&mut self, t: impl Into<String>, label: &str, tip: &str, id: u64) {
        self.push(t.into(), ToastKind::Success, 5.0);
        if let Some(last) = self.items.last_mut() {
            last.action = Some((label.to_string(), tip.to_string(), id));
        }
    }

    /// Take away the notice whose button has `id` (what it offers was done another way).
    pub fn dismiss(&mut self, id: u64) {
        self.items.retain(|t| t.action.as_ref().is_none_or(|a| a.2 != id));
    }

    fn push(&mut self, text: String, kind: ToastKind, secs: f32) {
        self.items.retain(|t| t.text != text);
        let now = Instant::now();
        self.items.push(Toast { text, kind, until: now + Duration::from_secs_f32(secs), born: now, action: None });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }

    /// Draw the notices. Returns the id of a toast button clicked this frame.
    pub fn show(&mut self, ctx: &egui::Context, p: &Palette) -> Option<u64> {
        let now = Instant::now();
        // Kept a moment past their time while they fade out.
        self.items.retain(|t| t.until + TOAST_FADE_OUT > now);
        if self.items.is_empty() {
            return None;
        }
        let mut clicked = None;
        let screen = ctx.content_rect();
        let mut y = screen.max.y - self.bottom.unwrap_or(44.0);
        let mut animating = false;
        let pointer = ctx.pointer_hover_pos();
        for (i, t) in self.items.iter_mut().enumerate().rev() {
            let (icon, color) = match t.kind {
                ToastKind::Info => (I::INFO, p.accent_text),
                ToastKind::Success => (I::CHECK_CIRCLE, p.ok),
                ToastKind::Error => (I::WARNING_CIRCLE, p.danger),
            };
            // Slide up 8 pt and fade in over 160 ms.
            let age = now.duration_since(t.born).as_secs_f32();
            let k = (age / 0.16).min(1.0);
            let k = 1.0 - (1.0 - k) * (1.0 - k);
            // Then fade out with a 4 pt drop.
            let out = toast_fade_out(now, t.until);
            let leaving = t.until <= now;
            animating |= k < 1.0 || leaving;
            // Above the panels and the status bar but below floating windows and
            // dialogs, so a toast never hides a window's buttons.
            let resp = egui::Area::new(egui::Id::unique(("toast", i)))
                .order(egui::Order::Background)
                .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, y - screen.max.y + 8.0 * (1.0 - k) + 4.0 * (1.0 - out)))
                .interactable(!leaving)
                .show(ctx, |ui| {
                    ui.multiply_opacity(k * out);
                    egui::Frame::new()
                        .fill(p.raised)
                        .stroke(Stroke::new(1.0, p.border))
                        .shadow(theme::popover_shadow(p))
                        .corner_radius(CornerRadius::same(radius::CARD))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(560.0);
                            ui.set_min_height(20.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new(icon).color(color).size(16.0));
                                ui.add(egui::Label::new(RichText::new(&t.text).font(text::body()).color(p.text)).wrap());
                                if let Some((label, tip, id)) = &t.action {
                                    ui.add_space(4.0);
                                    let b = ui.add(egui::Button::new(RichText::new(label).font(text::body_strong()).color(p.accent_text)).frame(false));
                                    if b.on_hover_text(tip.as_str()).clicked() && !leaving {
                                        clicked = Some(*id);
                                    }
                                }
                            });
                        })
                });
            // A toast with a button stays while the pointer is on it; once used it goes.
            if t.action.is_some() {
                if clicked.is_some_and(|c| t.action.as_ref().is_some_and(|a| a.2 == c)) {
                    t.until = now;
                } else if !leaving && pointer.is_some_and(|pos| resp.response.rect.contains(pos)) {
                    t.until = t.until.max(now + Duration::from_millis(1500));
                }
            }
            y -= resp.response.rect.height() + 8.0;
        }
        if animating {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        clicked
    }
}

// ====================================================================== dialogs

/// Simple modal-like text prompt state (rename, new folder, ...).
pub struct Prompt {
    pub title: String,
    pub value: String,
    pub hint: String,
    pub focus_requested: bool,
    /// Shown under the field (e.g. "a file with that name exists"); the prompt stays open.
    pub error: Option<String>,
}

impl Prompt {
    pub fn new(title: &str, value: &str, hint: &str) -> Self {
        Prompt { title: title.into(), value: value.into(), hint: hint.into(), focus_requested: false, error: None }
    }
}

/// Returns Some(true)=OK, Some(false)=Cancel, None=still open. Enter = OK, Esc = Cancel.
pub fn show_prompt(ctx: &egui::Context, prompt: &mut Prompt) -> Option<bool> {
    let p = theme::palette(ctx);
    let mut result = None;
    modal(ctx, egui::Id::unique("prompt"), 400.0, |ui| {
        modal_title(ui, &prompt.title);
        ui.add_space(4.0);
        let te = ui.add(egui::TextEdit::singleline(&mut prompt.value).hint_text(&prompt.hint).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, size::CONTROL)));
        if !prompt.focus_requested {
            te.request_focus();
            // Select the base name (without extension) like Explorer does.
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), te.id) {
                let end = prompt.value.rfind('.').filter(|&i| i > 0).unwrap_or(prompt.value.len());
                let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(prompt.value[..end].chars().count()));
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), te.id);
            }
            prompt.focus_requested = true;
        } else if prompt.error.is_some() && !te.has_focus() && !te.lost_focus() {
            te.request_focus();
        }
        if te.changed() {
            prompt.error = None;
        }
        if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            result = Some(true);
        }
        if let Some(e) = &prompt.error {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(e).color(p.danger).size(12.5)).wrap());
        }
        if let Some(r) = dialog_buttons(ui, &p, "Cancel", "OK", ButtonKind::Primary, true) {
            result = Some(r);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            result = Some(false);
        }
    });
    result
}

/// Confirmation dialog. Returns Some(true) confirm / Some(false) cancel.
/// Esc cancels. Enter confirms only when the action is not destructive (`danger`);
/// see [`show_confirm_with`] for a destructive action that is undoable.
pub fn show_confirm(ctx: &egui::Context, title: &str, body: &str, confirm: &str, danger: bool, p: &Palette) -> Option<bool> {
    let kind = if danger { ButtonKind::Danger } else { ButtonKind::Primary };
    show_confirm_with(ctx, title, body, confirm, kind, !danger, p)
}

/// [`show_confirm`] with the button style and Enter behaviour chosen separately, e.g.
/// a red "Delete" that still confirms on Enter because the Recycle Bin can undo it
/// (as in Explorer).
pub fn show_confirm_with(ctx: &egui::Context, title: &str, body: &str, confirm: &str, kind: ButtonKind, enter_confirms: bool, p: &Palette) -> Option<bool> {
    let mut result = None;
    modal(ctx, egui::Id::unique(("confirm", title)), 400.0, |ui| {
        modal_title(ui, title);
        modal_body(ui, body);
        if let Some(r) = dialog_buttons(ui, p, "Cancel", confirm, kind, true) {
            result = Some(r);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            result = Some(false);
        }
        if enter_confirms && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            result = Some(true);
        }
    });
    result
}

// ====================================================================== screen readers

fn list_focus_key() -> Id {
    Id::new("lumen-list-focus")
}

/// While a screen reader is connected, give the keyboard focus to `resp`, the
/// focused item of a list drawn by hand (the browser grid), so the reader
/// says it as the list's own keys move through it. Only when no other widget
/// has the focus or the list had it: a text field or a button reached with
/// Tab keeps it. egui does not move this focus with the arrow keys or Tab;
/// the list handles them, and [`wants_keyboard`] ignores it.
pub fn list_focus(ui: &Ui, resp: &Response) {
    let ctx = ui.ctx();
    // Only widgets that report their info have a node, and only while AccessKit is on.
    if !ctx.has_accesskit_node(resp.id) {
        return;
    }
    let pass = ctx.cumulative_pass_nr();
    let focused = ctx.memory(|m| m.focused());
    let ours = match focused {
        None => true,
        Some(f) => is_list_focus(ctx, f),
    };
    if ours {
        let id = resp.id;
        ctx.memory_mut(|m| {
            m.request_focus(id);
            m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false });
        });
        ctx.data_mut(|d| d.insert_temp(list_focus_key(), (id, pass)));
    }
}

/// `id` is the list item [`list_focus`] focused this pass or the last one.
fn is_list_focus(ctx: &egui::Context, id: Id) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(Id, u64)>(list_focus_key())).is_some_and(|(f, n)| f == id && n + 1 >= pass)
}

/// A widget that takes keys has the keyboard focus (a text field, a button
/// reached with Tab), so shortcuts should wait. `egui_wants_keyboard_input`,
/// except for a list item that only holds the focus for a screen reader
/// ([`list_focus`]).
pub fn wants_keyboard(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|f| !is_list_focus(ctx, f))
}

// ====================================================================== zoom navigator

/// Largest size of the zoom navigator's overview (points).
const NAVIGATOR_MAX: Vec2 = Vec2::new(176.0, 132.0);
/// Gap between the navigator and the edge of its area (and what it avoids).
const NAVIGATOR_MARGIN: f32 = 12.0;
/// Seconds the navigator stays after the view last moved; then it fades out.
const NAVIGATOR_LINGER: f64 = 2.5;

/// Where the zoom navigator of an image `aspect` (width / height) goes in
/// `area`: at most [`NAVIGATOR_MAX`] and 30% of the area, in the
/// bottom-right corner, else clear of the rectangles in `avoid` (a toolbar,
/// a histogram): above them at the right edge, or failing that left of
/// them, as far right and as low as it goes. `None` when it would be too
/// small or nothing is clear.
pub fn navigator_rect(area: Rect, aspect: f32, avoid: &[Rect]) -> Option<Rect> {
    if !area.is_positive() || !aspect.is_finite() || aspect <= 0.0 {
        return None;
    }
    let max = Vec2::new(NAVIGATOR_MAX.x.min(area.width() * 0.3), NAVIGATOR_MAX.y.min(area.height() * 0.3));
    let size = if max.x / max.y > aspect { Vec2::new(max.y * aspect, max.y) } else { Vec2::new(max.x, max.x / aspect) };
    if size.min_elem() < 36.0 {
        return None;
    }
    let m = NAVIGATOR_MARGIN;
    let corner = area.max - size - Vec2::splat(m);
    let mut xs: Vec<f32> = std::iter::once(corner.x).chain(avoid.iter().map(|a| a.min.x - m - size.x)).filter(|x| *x <= corner.x).collect();
    let mut ys: Vec<f32> = std::iter::once(corner.y).chain(avoid.iter().map(|a| a.min.y - m - size.y)).filter(|y| *y <= corner.y).collect();
    xs.sort_by(|a, b| b.total_cmp(a));
    ys.sort_by(|a, b| b.total_cmp(a));
    let clear = |r: &Rect| area.contains_rect(*r) && !avoid.iter().any(|a| a.intersects(r.expand(m / 2.0)));
    xs.iter().flat_map(|x| ys.iter().map(move |y| Rect::from_min_size(Pos2::new(*x, *y), size))).find(clear)
}

/// What the zoom navigator keeps between frames.
#[derive(Clone, Copy, Default)]
struct NavigatorState {
    /// The part of the image on screen last frame.
    shown: Option<Rect>,
    /// When the view last moved or the pointer was last on the navigator
    /// (input time, seconds).
    active_at: f64,
    /// While dragging: the pointer's offset from the frame's centre.
    grab: Option<Vec2>,
    /// The pass it was last shown in: not shown in the previous pass (the
    /// image fitted, another image) counts as a change of view.
    pass: u64,
}

/// What [`navigator`] did this frame.
pub struct NavigatorOut {
    /// It was drawn (callers keep their image overlays off it).
    pub visible: bool,
    /// The user moved the view: its new centre, as fractions of the image.
    pub pan_to: Option<Pos2>,
}

/// The zoom navigator: the whole image (`tex`) in `rect` (see
/// [`navigator_rect`]) with the part on screen (`shown`, fractions 0..1 of
/// the image) framed and the rest dimmed. Drag the frame to pan; click or
/// drag beside it to jump there. It shows while the view moves and while
/// the pointer is over it, and fades out a moment after.
pub fn navigator(ui: &mut Ui, id: Id, rect: Rect, tex: egui::TextureId, shown: Rect) -> NavigatorOut {
    let unit = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let shown = Rect::from_min_max(unit.clamp(shown.min), unit.clamp(shown.max));
    let now = ui.input(|i| i.time);
    let mut st: NavigatorState = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let pass = ui.ctx().cumulative_pass_nr();
    let moved = st.pass + 1 != pass || st.shown.is_none_or(|s| (s.min - shown.min).length() > 1e-4 || (s.max - shown.max).length() > 1e-4);
    st.shown = Some(shown);
    st.pass = pass;
    if moved || st.grab.is_some() || ui.rect_contains_pointer(rect) {
        st.active_at = now;
    }
    let left = NAVIGATOR_LINGER - (now - st.active_at);
    let t = ui.ctx().animate_bool_with_time(id.with("fade"), left > 0.0, 0.25);
    if left > 0.0 {
        ui.ctx().request_repaint_after(Duration::from_secs_f64(left));
    }
    let mut out = NavigatorOut { visible: t > 0.0, pan_to: None };
    if t <= 0.0 {
        // Faded out: the corner belongs to the image again (hovering it
        // brings the navigator back).
        st.grab = None;
        ui.data_mut(|d| d.insert_temp(id, st));
        return out;
    }
    let frame = Rect::from_min_max(rect.lerp_inside(shown.min.to_vec2()), rect.lerp_inside(shown.max.to_vec2()));
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let to_image = |p: Pos2| unit.clamp(((p - rect.min) / rect.size()).to_pos2());
    if resp.drag_started_by(egui::PointerButton::Primary) {
        // The frame moves from where it was taken; pressed beside it, it jumps there.
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(frame.center());
        st.grab = Some(if frame.contains(origin) { origin - frame.center() } else { Vec2::ZERO });
    }
    let dragging = st.grab.is_some() && resp.dragged_by(egui::PointerButton::Primary);
    if dragging {
        if let (Some(g), Some(p)) = (st.grab, resp.interact_pointer_pos()) {
            out.pan_to = Some(to_image(p - g));
        }
    } else {
        st.grab = None;
        if resp.clicked() {
            out.pan_to = resp.interact_pointer_pos().map(to_image);
        }
    }
    if ui.is_rect_visible(rect) {
        let a = |v: u8| (v as f32 * t).round() as u8;
        let painter = ui.painter();
        let back = rect.expand(3.0);
        painter.rect_filled(back, CornerRadius::same(radius::CONTROL), Color32::from_black_alpha(a(190)));
        let mut mesh = egui::Mesh::with_texture(tex);
        mesh.add_rect_with_uv(rect, unit, Color32::WHITE.gamma_multiply(t));
        painter.add(egui::Shape::mesh(mesh));
        // What is off screen is dimmed; what is on it is framed.
        let dim = Color32::from_black_alpha(a(130));
        for r in [
            Rect::from_min_max(rect.min, egui::pos2(rect.max.x, frame.min.y)),
            Rect::from_min_max(egui::pos2(rect.min.x, frame.max.y), rect.max),
            Rect::from_min_max(egui::pos2(rect.min.x, frame.min.y), egui::pos2(frame.min.x, frame.max.y)),
            Rect::from_min_max(egui::pos2(frame.max.x, frame.min.y), egui::pos2(rect.max.x, frame.max.y)),
        ] {
            if r.is_positive() {
                painter.rect_filled(r, CornerRadius::ZERO, dim);
            }
        }
        let frame = frame.intersect(rect.shrink(1.0));
        painter.rect_stroke(frame, CornerRadius::ZERO, Stroke::new(3.0, Color32::from_black_alpha(a(150))), StrokeKind::Outside);
        painter.rect_stroke(frame, CornerRadius::ZERO, Stroke::new(1.5, Color32::from_white_alpha(a(240))), StrokeKind::Inside);
        painter.rect_stroke(back, CornerRadius::same(radius::CONTROL), Stroke::new(1.0, Color32::from_white_alpha(a(36))), StrokeKind::Inside);
    }
    if dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        resp.on_hover_text("Drag the frame to pan, or click to jump there");
    }
    ui.data_mut(|d| d.insert_temp(id, st));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_keys_splitting() {
        use SheetKey::*;
        let cap = |s: &str| Cap(s.to_string());
        let sep = |s: &str| Sep(s.to_string());
        assert_eq!(sheet_keys("Ctrl+Z  /  Ctrl+Y"), vec![cap("Ctrl"), Plus, cap("Z"), sep("/"), cap("Ctrl"), Plus, cap("Y")]);
        assert_eq!(sheet_keys("0 - 5"), vec![cap("0"), sep("-"), cap("5")]);
        assert_eq!(sheet_keys("+ / -"), vec![cap("+"), sep("/"), cap("-")]);
        assert_eq!(sheet_keys("/ / Ctrl++"), vec![cap("/"), sep("/"), cap("Ctrl"), Plus, cap("+")]);
        assert_eq!(sheet_keys("Double-click  or  F"), vec![cap("Double-click"), sep("or"), cap("F")]);
        assert_eq!(sheet_keys("Left Right"), vec![cap("Left"), cap("Right")]);
        assert_eq!(sheet_keys("Wheel\u{a0}down"), vec![cap("Wheel\u{a0}down")]);
        assert_eq!(sheet_keys("Ctrl+"), vec![cap("Ctrl+")]);
        assert!(sheet_keys("").is_empty());
    }

    #[test]
    fn accessible_names_drop_the_shortcut() {
        assert_eq!(accessible_name("Rotate left (Ctrl+L)"), "Rotate left");
        assert_eq!(accessible_name("Back to the browser  (Esc)"), "Back to the browser");
        assert_eq!(accessible_name("Filmstrip: thumbnails of the folder"), "Filmstrip: thumbnails of the folder");
        assert_eq!(accessible_name("(F1)"), "(F1)");
        assert_eq!(accessible_name(""), "");
    }

    #[test]
    fn focus_rings_follow_the_keyboard_not_the_mouse() {
        // Nothing shows until a navigation key is pressed.
        assert!(!keyboard_focus_next(false, false, false));
        assert!(keyboard_focus_next(false, true, false));
        // It stays on while the user keeps to the keyboard...
        assert!(keyboard_focus_next(true, false, false));
        // ...and goes with the next click, even with a key in the same frame.
        assert!(!keyboard_focus_next(true, false, true));
        assert!(!keyboard_focus_next(false, true, true));
        assert!(is_nav_key(egui::Key::Tab) && is_nav_key(egui::Key::ArrowDown));
        assert!(!is_nav_key(egui::Key::Enter) && !is_nav_key(egui::Key::A));
    }

    #[test]
    fn shortcut_splitting() {
        assert_eq!(split_shortcut("Ctrl+Shift+K"), vec![vec!["Ctrl", "Shift", "K"]]);
        assert_eq!(split_shortcut("Ctrl++ / F2"), vec![vec!["Ctrl".to_string(), "+".to_string()], vec!["F2".to_string()]]);
        assert_eq!(split_shortcut("+"), vec![vec!["+"]]);
        assert!(split_shortcut("").is_empty());
    }

    #[test]
    fn rail_mapping_round_trips() {
        for log in [false, true] {
            let r = Rail { x0: 0.0, x1: 100.0, min: 0.0, max: 8192.0, log };
            for v in [0.0, 1.0, 256.0, 8192.0] {
                assert!((r.v_of(r.t_of(v)) - v).abs() < 1e-6 * v.max(1.0), "log={log} v={v}");
            }
        }
        let r = Rail { x0: 0.0, x1: 100.0, min: -5.0, max: 5.0, log: false };
        assert_eq!(r.x_of(0.0), 50.0);
    }

    #[test]
    fn navigator_sits_in_the_corner_clear_of_other_controls() {
        let near = |a: Pos2, b: Pos2| (a - b).length() < 1e-3;
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let r = navigator_rect(area, 4.0 / 3.0, &[]).unwrap();
        assert!((r.size() - Vec2::new(176.0, 132.0)).length() < 1e-3, "{r:?}");
        assert!(near(r.max, Pos2::new(1268.0, 788.0)), "{r:?}");
        // A portrait image keeps its shape and the size limit.
        let p = navigator_rect(area, 0.75, &[]).unwrap();
        assert!((p.width() / p.height() - 0.75).abs() < 1e-3 && p.height() <= 132.01 && near(p.max, r.max), "{p:?}");
        // A toolbar across the bottom: above it, still at the right.
        let bar = Rect::from_min_max(Pos2::new(200.0, 744.0), Pos2::new(1270.0, 788.0));
        let r = navigator_rect(area, 4.0 / 3.0, &[bar]).unwrap();
        assert!(!r.intersects(bar) && near(r.max, Pos2::new(1268.0, bar.min.y - 12.0)), "{r:?}");
        // A panel down the right side: left of it, at the bottom.
        let side = Rect::from_min_max(Pos2::new(1100.0, 0.0), Pos2::new(1280.0, 800.0));
        let r = navigator_rect(area, 4.0 / 3.0, &[side]).unwrap();
        assert!(!r.intersects(side) && near(r.max, Pos2::new(side.min.x - 12.0, 788.0)), "{r:?}");
        // Too small an area, or nowhere clear: none.
        assert!(navigator_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 80.0)), 1.5, &[]).is_none());
        assert!(navigator_rect(area, 4.0 / 3.0, &[area]).is_none());
        assert!(navigator_rect(area, f32::NAN, &[]).is_none());
    }

    #[test]
    fn toasts_fade_out_after_their_time() {
        let until = Instant::now();
        assert_eq!(toast_fade_out(until - Duration::from_millis(50), until), 1.0);
        assert_eq!(toast_fade_out(until, until), 1.0);
        let half = toast_fade_out(until + Duration::from_millis(100), until);
        assert!((half - 0.5).abs() < 0.01, "{half}");
        assert_eq!(toast_fade_out(until + Duration::from_millis(300), until), 0.0);
    }

    #[test]
    fn toast_buttons_and_dismiss() {
        let mut t = Toasts::default();
        t.info("Plain");
        t.with_action("Rated 3 stars", "Undo", "Undo  (Ctrl+Z)", 7);
        t.with_action("Flagged", "Undo", "Undo  (Ctrl+Z)", 8);
        assert_eq!(t.items.iter().filter_map(|x| x.action.as_ref().map(|a| a.2)).collect::<Vec<_>>(), vec![7, 8]);
        // Undone another way: only that notice goes.
        t.dismiss(7);
        assert_eq!(t.items.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), vec!["Plain", "Flagged"]);
        // The same text again replaces the old notice (and its button).
        t.with_action("Flagged", "Undo", "", 9);
        assert_eq!(t.items.len(), 2);
        assert_eq!(t.items[1].action.as_ref().map(|a| a.2), Some(9));
    }
}

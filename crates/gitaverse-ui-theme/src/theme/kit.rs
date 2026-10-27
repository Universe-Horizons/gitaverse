//! The Gitaverse tokens applied to GPUI Kit's theme, so Kit widgets (inputs, lists, popovers,
//! scrollbars, tooltips) look like the prototype (rust-coding-standards.md §15.1: Kit widgets
//! are styled once, here).

use gpui::{App, Hsla, Rgba};
use gpui_component::{Theme as KitTheme, ThemeMode};

use crate::fonts;
use crate::metrics;
use crate::palette;
use crate::theme::Theme;

/// Applies `tokens` to GPUI Kit's global theme: the mode (light for the light theme, dark
/// otherwise, as `color-scheme` in `tokens.css`), every colour Kit widgets read, the Geist
/// families and sizes, and the radii of `app.css`. Does nothing before `gpui_component::init`
/// installed Kit's theme.
pub(crate) fn apply(cx: &mut App, tokens: &Theme) {
    if !cx.has_global::<KitTheme>() {
        return;
    }
    let mode = if tokens.kind == gitaverse_ui_model::ThemeKind::Light {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    if KitTheme::global(cx).mode != mode {
        // Loads Kit's own theme of that mode first; the colours below replace it.
        KitTheme::change(mode, None, cx);
    }
    KitTheme::update(cx, |kit| map(kit, tokens));
}

fn hsla(color: Rgba) -> Hsla {
    color.into()
}

/// The token for every Kit colour. Hover and active shades of solid fills mix the fill with
/// the text colour, as the prototype's hover rules lighten (`.btn:hover`).
pub(crate) fn map(kit: &mut KitTheme, t: &Theme) {
    kit.font_family = fonts::SANS.into();
    kit.mono_font_family = fonts::MONO.into();
    kit.font_size = metrics::font::BODY;
    kit.mono_font_size = metrics::font::CODE;
    kit.radius = metrics::radius::CONTROL;
    kit.radius_lg = metrics::radius::MENU;
    kit.shadow = true;
    kit.focus_ring = true;

    let text = hsla(t.text);
    let shade = |fill: Rgba, amount: f32| hsla(fill).blend(hsla(t.text).opacity(amount));
    let c = &mut kit.colors;
    c.background = hsla(t.bg);
    c.foreground = text;
    c.border = hsla(t.line2);
    c.input = hsla(t.line2);
    c.ring = hsla(t.focus);
    c.caret = text;
    c.selection = hsla(t.accent_soft);
    c.overlay = hsla(palette::MODAL_BACKDROP);
    c.window_border = hsla(t.line);

    c.accent = hsla(t.accent_soft);
    c.accent_foreground = text;
    c.muted = hsla(t.surface);
    c.muted_foreground = hsla(t.muted);
    c.popover = hsla(t.raised);
    c.popover_foreground = text;
    c.group_box = hsla(t.surface);
    c.group_box_foreground = text;
    c.accordion = hsla(t.surface);
    c.skeleton = hsla(t.surface);
    c.description_list_label = hsla(t.surface);
    c.description_list_label_foreground = hsla(t.muted);

    c.primary = hsla(t.accent);
    c.primary_foreground = hsla(t.ink);
    c.primary_hover = shade(t.accent, 0.12);
    c.primary_active = shade(t.accent, 0.2);
    c.secondary = hsla(t.surface);
    c.secondary_foreground = text;
    c.secondary_hover = hsla(t.line2);
    c.secondary_active = hsla(t.line2);
    c.danger = hsla(t.del);
    c.danger_foreground = hsla(palette::WHITE);
    c.danger_hover = shade(t.del, 0.12);
    c.danger_active = shade(t.del, 0.2);
    c.success = hsla(t.add);
    c.success_foreground = hsla(t.ink);
    c.success_hover = shade(t.add, 0.12);
    c.success_active = shade(t.add, 0.2);
    c.warning = hsla(t.warn);
    c.warning_foreground = hsla(palette::INK_DARK);
    c.warning_hover = shade(t.warn, 0.12);
    c.warning_active = shade(t.warn, 0.2);
    c.info = hsla(t.accent);
    c.info_foreground = hsla(t.ink);
    c.info_hover = shade(t.accent, 0.12);
    c.info_active = shade(t.accent, 0.2);

    c.button = hsla(t.surface);
    c.button_foreground = text;
    c.button_hover = hsla(t.line2);
    c.button_active = hsla(t.line2);
    c.button_primary = c.primary;
    c.button_primary_foreground = c.primary_foreground;
    c.button_primary_hover = c.primary_hover;
    c.button_primary_active = c.primary_active;
    c.button_secondary = c.secondary;
    c.button_secondary_foreground = c.secondary_foreground;
    c.button_secondary_hover = c.secondary_hover;
    c.button_secondary_active = c.secondary_active;
    c.button_danger = c.danger;
    c.button_danger_foreground = c.danger_foreground;
    c.button_danger_hover = c.danger_hover;
    c.button_danger_active = c.danger_active;
    c.button_success = c.success;
    c.button_success_foreground = c.success_foreground;
    c.button_success_hover = c.success_hover;
    c.button_success_active = c.success_active;
    c.button_warning = c.warning;
    c.button_warning_foreground = c.warning_foreground;
    c.button_warning_hover = c.warning_hover;
    c.button_warning_active = c.warning_active;
    c.button_info = c.info;
    c.button_info_foreground = c.info_foreground;
    c.button_info_hover = c.info_hover;
    c.button_info_active = c.info_active;

    c.link = hsla(t.accent);
    c.link_hover = hsla(t.focus);
    c.link_active = hsla(t.focus);

    c.list = hsla(palette::TRANSPARENT);
    c.list_even = hsla(palette::TRANSPARENT);
    c.list_head = hsla(t.surface);
    c.list_hover = hsla(t.surface);
    c.list_active = hsla(t.accent_soft);
    c.list_active_border = hsla(t.accent);
    c.table = hsla(palette::TRANSPARENT);
    c.table_even = hsla(palette::TRANSPARENT);
    c.table_head = hsla(t.surface);
    c.table_head_foreground = hsla(t.muted);
    c.table_foot = hsla(t.surface);
    c.table_foot_foreground = hsla(t.muted);
    c.table_hover = hsla(t.surface);
    c.table_active = hsla(t.accent_soft);
    c.table_active_border = hsla(t.accent);
    c.table_row_border = hsla(t.line);

    c.scrollbar = hsla(palette::TRANSPARENT);
    c.scrollbar_thumb = hsla(t.line2);
    c.scrollbar_thumb_hover = hsla(t.muted);
    c.drag_border = hsla(t.accent);
    c.drop_target = hsla(t.accent_soft);
    c.progress_bar = hsla(t.accent);
    c.slider_bar = hsla(t.accent);
    c.slider_thumb = hsla(t.text);
    c.switch = hsla(t.line2);
    c.switch_thumb = hsla(t.text);
    c.chart_1 = hsla(palette::LANE_COLORS[0]);
    c.chart_2 = hsla(palette::LANE_COLORS[1]);
    c.chart_3 = hsla(palette::LANE_COLORS[2]);
    c.chart_4 = hsla(palette::LANE_COLORS[3]);
    c.chart_5 = hsla(palette::LANE_COLORS[4]);
    c.chart_bullish = hsla(t.add);
    c.chart_bearish = hsla(t.del);
    c.chart_grid = hsla(t.line);

    c.tab = hsla(palette::TRANSPARENT);
    c.tab_active = hsla(t.bg);
    c.tab_active_foreground = text;
    c.tab_bar = hsla(t.panel);
    c.tab_bar_segmented = hsla(t.surface);
    c.tab_foreground = hsla(t.muted);
    c.title_bar = hsla(t.panel);
    c.title_bar_border = hsla(t.line);
    c.status_bar = hsla(t.panel);
    c.status_bar_border = hsla(t.line);
    c.sidebar = hsla(t.panel);
    c.sidebar_foreground = text;
    c.sidebar_border = hsla(t.line);
    c.sidebar_accent = hsla(t.accent_soft);
    c.sidebar_accent_foreground = text;
    c.sidebar_primary = hsla(t.accent);
    c.sidebar_primary_foreground = hsla(t.ink);

    c.red = hsla(t.del);
    c.red_light = hsla(t.del_bg);
    c.green = hsla(t.add);
    c.green_light = hsla(t.add_bg);
    c.yellow = hsla(t.warn);
    c.yellow_light = hsla(t.warn_bg);
    c.blue = hsla(palette::LANE_COLORS[0]);
    c.blue_light = hsla(t.ours_bg);
    c.magenta = hsla(palette::LANE_COLORS[3]);
    c.magenta_light = hsla(palette::LANE_COLORS[3]).opacity(0.15);
    c.cyan = hsla(palette::LANE_COLORS[7]);
    c.cyan_light = hsla(palette::LANE_COLORS[7]).opacity(0.15);
}

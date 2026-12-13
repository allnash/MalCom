//! How MalCom Scope looks: colours, type sizes, spacing and corner shapes.
//!
//! All of it is set here, once, when the window opens. The controls
//! themselves are not styled one by one, so changing the look is a change to
//! this file and to nothing that decides what a button does.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Vec2};

/// Behind everything. The panels are transparent over it.
pub const BACKGROUND: Color32 = Color32::from_rgb(12, 16, 24);
/// Plots and text fields: a little deeper than the background.
const WELL: Color32 = Color32::from_rgb(8, 11, 17);
/// Buttons and other controls at rest, under the pointer, and pressed.
const CONTROL: Color32 = Color32::from_rgb(28, 36, 50);
const CONTROL_HOVER: Color32 = Color32::from_rgb(38, 49, 68);
const CONTROL_PRESSED: Color32 = Color32::from_rgb(48, 62, 86);
const OUTLINE: Color32 = Color32::from_rgb(44, 56, 76);
const TEXT: Color32 = Color32::from_rgb(214, 222, 235);
const TEXT_STRONG: Color32 = Color32::from_rgb(240, 245, 252);
const TEXT_DIM: Color32 = Color32::from_rgb(132, 146, 168);
/// The scope's green, as used for the received trace.
const ACCENT: Color32 = Color32::from_rgb(18, 199, 156);
/// What is switched on or selected: the accent, deep enough for white text.
const SELECTED: Color32 = Color32::from_rgb(12, 124, 100);

pub fn apply(ctx: &egui::Context) {
    // The background is always dark, so the controls must be too, whatever
    // the system's Light or Dark setting.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(21.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        ]
        .into();

        let spacing = &mut style.spacing;
        spacing.item_spacing = Vec2::new(8.0, 6.0);
        spacing.button_padding = Vec2::new(10.0, 5.0);
        spacing.interact_size.y = 26.0;

        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = Color32::from_rgb(18, 23, 33);
        visuals.extreme_bg_color = WELL;
        visuals.faint_bg_color = Color32::from_rgb(18, 23, 33);
        visuals.code_bg_color = WELL;
        visuals.hyperlink_color = ACCENT;
        visuals.weak_text_color = Some(TEXT_DIM);
        visuals.text_edit_bg_color = Some(WELL);
        visuals.slider_trailing_fill = true;
        visuals.selection.bg_fill = SELECTED;
        visuals.selection.stroke = Stroke::new(1.0, TEXT_STRONG);
        visuals.window_stroke = Stroke::new(1.0, OUTLINE);
        visuals.window_corner_radius = CornerRadius::same(10);
        visuals.menu_corner_radius = CornerRadius::same(8);

        let round = CornerRadius::same(6);
        let widgets = &mut visuals.widgets;
        // Labels, separators and frames.
        widgets.noninteractive.bg_fill = BACKGROUND;
        widgets.noninteractive.weak_bg_fill = BACKGROUND;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, OUTLINE);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        widgets.noninteractive.corner_radius = round;
        // Controls at rest.
        widgets.inactive.bg_fill = CONTROL;
        widgets.inactive.weak_bg_fill = CONTROL;
        widgets.inactive.bg_stroke = Stroke::new(1.0, OUTLINE);
        widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        widgets.inactive.corner_radius = round;
        // Under the pointer.
        widgets.hovered.bg_fill = CONTROL_HOVER;
        widgets.hovered.weak_bg_fill = CONTROL_HOVER;
        widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT_STRONG);
        widgets.hovered.corner_radius = round;
        widgets.hovered.expansion = 0.0;
        // Being pressed.
        widgets.active.bg_fill = CONTROL_PRESSED;
        widgets.active.weak_bg_fill = CONTROL_PRESSED;
        widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        widgets.active.fg_stroke = Stroke::new(1.5, TEXT_STRONG);
        widgets.active.corner_radius = round;
        widgets.active.expansion = 0.0;
        // A menu or a combo box that is open.
        widgets.open.bg_fill = CONTROL_HOVER;
        widgets.open.weak_bg_fill = CONTROL_HOVER;
        widgets.open.bg_stroke = Stroke::new(1.0, OUTLINE);
        widgets.open.fg_stroke = Stroke::new(1.0, TEXT_STRONG);
        widgets.open.corner_radius = round;
    });
}

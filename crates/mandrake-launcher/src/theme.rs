use egui::{Color32, Stroke};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LauncherTheme {
    #[default]
    System,
    Light,
    Dark,
}

impl LauncherTheme {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub const fn config_value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub const fn to_egui_preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LauncherPalette {
    pub canvas_bg: Color32,
    pub chrome_bg: Color32,
    pub chrome_border: Color32,
    pub card_bg: Color32,
    pub card_border: Color32,
    pub card_hover_bg: Color32,
    pub card_hover_border: Color32,
    pub card_selected_bg: Color32,
    pub card_selected_border: Color32,

    pub title_text: Color32,
    pub heading_text: Color32,
    pub body_text: Color32,
    pub secondary_text: Color32,
    pub muted_text: Color32,
    pub accent_text: Color32,

    pub selected_badge_bg: Color32,
    pub selected_badge_border: Color32,
    pub selected_badge_text: Color32,

    pub capture_bg: Color32,
    pub capture_border: Color32,
    pub capture_text: Color32,

    pub status_ok_text: Color32,
    pub status_warn_text: Color32,
    pub status_error_text: Color32,

    pub info_banner_bg: Color32,
    pub info_banner_border: Color32,
    pub info_banner_text: Color32,

    pub warn_banner_bg: Color32,
    pub warn_banner_border: Color32,
    pub warn_banner_text: Color32,

    pub notice_error_bg: Color32,
    pub notice_error_border: Color32,
    pub notice_error_text: Color32,

    pub error_banner_bg: Color32,
    pub error_banner_border: Color32,
    pub error_banner_text: Color32,
    pub error_banner_detail_text: Color32,

    pub play_enabled_bg: Color32,
    pub play_enabled_text: Color32,
    pub play_disabled_bg: Color32,
    pub play_disabled_text: Color32,

    pub danger_btn_bg: Color32,
    pub danger_btn_text: Color32,
}

impl LauncherPalette {
    pub fn for_ui(ui: &egui::Ui) -> Self {
        Self::for_dark_mode(ui.visuals().dark_mode)
    }

    pub const fn for_dark_mode(dark_mode: bool) -> Self {
        if dark_mode {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub const fn dark() -> Self {
        Self {
            canvas_bg: Color32::from_rgb(20, 22, 27),
            chrome_bg: Color32::from_rgb(24, 27, 34),
            chrome_border: Color32::from_rgb(42, 47, 58),
            card_bg: Color32::from_rgb(26, 29, 36),
            card_border: Color32::from_rgb(48, 53, 66),
            card_hover_bg: Color32::from_rgb(31, 36, 46),
            card_hover_border: Color32::from_rgb(84, 102, 132),
            card_selected_bg: Color32::from_rgb(28, 39, 56),
            card_selected_border: Color32::from_rgb(86, 152, 238),

            title_text: Color32::from_rgb(235, 240, 248),
            heading_text: Color32::from_rgb(228, 234, 246),
            body_text: Color32::from_rgb(228, 234, 244),
            secondary_text: Color32::from_gray(182),
            muted_text: Color32::from_gray(150),
            accent_text: Color32::from_rgb(148, 192, 248),

            selected_badge_bg: Color32::from_rgb(44, 96, 168),
            selected_badge_border: Color32::from_rgb(104, 164, 245),
            selected_badge_text: Color32::WHITE,

            capture_bg: Color32::from_rgb(48, 102, 178),
            capture_border: Color32::from_rgb(130, 188, 255),
            capture_text: Color32::WHITE,

            status_ok_text: Color32::from_rgb(115, 215, 145),
            status_warn_text: Color32::from_rgb(245, 195, 85),
            status_error_text: Color32::from_rgb(245, 115, 115),

            info_banner_bg: Color32::from_rgb(35, 42, 56),
            info_banner_border: Color32::from_rgb(80, 120, 180),
            info_banner_text: Color32::from_rgb(200, 220, 250),

            warn_banner_bg: Color32::from_rgb(56, 46, 22),
            warn_banner_border: Color32::from_rgb(195, 155, 65),
            warn_banner_text: Color32::from_rgb(252, 224, 142),

            notice_error_bg: Color32::from_rgb(60, 32, 24),
            notice_error_border: Color32::from_rgb(190, 100, 60),
            notice_error_text: Color32::from_rgb(255, 210, 185),

            error_banner_bg: Color32::from_rgb(66, 26, 28),
            error_banner_border: Color32::from_rgb(185, 72, 76),
            error_banner_text: Color32::from_rgb(255, 195, 195),
            error_banner_detail_text: Color32::from_rgb(245, 220, 220),

            play_enabled_bg: Color32::from_rgb(44, 128, 74),
            play_enabled_text: Color32::WHITE,
            play_disabled_bg: Color32::from_rgb(55, 60, 68),
            play_disabled_text: Color32::from_rgb(210, 216, 226),

            danger_btn_bg: Color32::from_rgb(165, 48, 52),
            danger_btn_text: Color32::WHITE,
        }
    }

    pub const fn light() -> Self {
        Self {
            canvas_bg: Color32::from_rgb(243, 245, 248),
            chrome_bg: Color32::from_rgb(255, 255, 255),
            chrome_border: Color32::from_rgb(212, 218, 228),
            card_bg: Color32::from_rgb(255, 255, 255),
            card_border: Color32::from_rgb(212, 218, 228),
            card_hover_bg: Color32::from_rgb(246, 249, 254),
            card_hover_border: Color32::from_rgb(142, 174, 220),
            card_selected_bg: Color32::from_rgb(236, 244, 255),
            card_selected_border: Color32::from_rgb(30, 102, 200),

            title_text: Color32::from_rgb(20, 24, 32),
            heading_text: Color32::from_rgb(26, 30, 38),
            body_text: Color32::from_rgb(26, 30, 38),
            secondary_text: Color32::from_rgb(74, 84, 102),
            muted_text: Color32::from_rgb(92, 103, 122),
            accent_text: Color32::from_rgb(24, 88, 178),

            selected_badge_bg: Color32::from_rgb(30, 102, 200),
            selected_badge_border: Color32::from_rgb(22, 82, 168),
            selected_badge_text: Color32::WHITE,

            capture_bg: Color32::from_rgb(30, 102, 200),
            capture_border: Color32::from_rgb(18, 72, 152),
            capture_text: Color32::WHITE,

            status_ok_text: Color32::from_rgb(20, 118, 54),
            status_warn_text: Color32::from_rgb(154, 92, 0),
            status_error_text: Color32::from_rgb(186, 34, 42),

            info_banner_bg: Color32::from_rgb(234, 242, 254),
            info_banner_border: Color32::from_rgb(136, 176, 232),
            info_banner_text: Color32::from_rgb(22, 66, 132),

            warn_banner_bg: Color32::from_rgb(255, 247, 224),
            warn_banner_border: Color32::from_rgb(212, 154, 34),
            warn_banner_text: Color32::from_rgb(122, 74, 0),

            notice_error_bg: Color32::from_rgb(254, 238, 234),
            notice_error_border: Color32::from_rgb(216, 116, 84),
            notice_error_text: Color32::from_rgb(142, 46, 18),

            error_banner_bg: Color32::from_rgb(254, 236, 238),
            error_banner_border: Color32::from_rgb(214, 96, 102),
            error_banner_text: Color32::from_rgb(146, 22, 30),
            error_banner_detail_text: Color32::from_rgb(96, 24, 30),

            play_enabled_bg: Color32::from_rgb(32, 124, 66),
            play_enabled_text: Color32::WHITE,
            play_disabled_bg: Color32::from_rgb(214, 220, 230),
            play_disabled_text: Color32::from_rgb(64, 72, 86),

            danger_btn_bg: Color32::from_rgb(192, 42, 48),
            danger_btn_text: Color32::WHITE,
        }
    }
}

pub fn dark_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(20, 22, 27);
    visuals.window_fill = Color32::from_rgb(26, 29, 36);
    visuals.extreme_bg_color = Color32::from_rgb(14, 16, 20);
    visuals.faint_bg_color = Color32::from_rgb(28, 31, 39);
    visuals.selection.bg_fill = Color32::from_rgb(48, 102, 178);
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(35, 39, 48);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(32, 36, 44);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(46, 52, 65);
    visuals.widgets.active.bg_fill = Color32::from_rgb(56, 65, 82);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(48, 53, 64));
    visuals
}

pub fn light_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = Color32::from_rgb(243, 245, 248);
    visuals.window_fill = Color32::from_rgb(255, 255, 255);
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgb(206, 213, 224));
    visuals.extreme_bg_color = Color32::from_rgb(250, 251, 253);
    visuals.faint_bg_color = Color32::from_rgb(243, 246, 250);
    visuals.selection.bg_fill = Color32::from_rgb(30, 102, 200);
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.hyperlink_color = Color32::from_rgb(24, 92, 186);
    visuals.warn_fg_color = Color32::from_rgb(154, 92, 0);
    visuals.error_fg_color = Color32::from_rgb(186, 34, 42);
    visuals.text_cursor.stroke = Stroke::new(2.0, Color32::from_rgb(30, 102, 200));

    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(243, 245, 248);
    visuals.widgets.noninteractive.weak_bg_fill = Color32::from_rgb(243, 245, 248);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(212, 218, 228));
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, Color32::from_rgb(26, 30, 38));

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(230, 235, 243);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(238, 241, 247);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(196, 204, 218));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::from_rgb(26, 30, 38));

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(220, 229, 243);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(224, 232, 245);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(122, 156, 208));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, Color32::from_rgb(16, 20, 28));

    visuals.widgets.active.bg_fill = Color32::from_rgb(202, 217, 240);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(206, 220, 242);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, Color32::from_rgb(30, 102, 200));
    visuals.widgets.active.fg_stroke = Stroke::new(2.0, Color32::from_rgb(12, 16, 24));

    visuals.widgets.open.bg_fill = Color32::from_rgb(224, 233, 246);
    visuals.widgets.open.weak_bg_fill = Color32::from_rgb(226, 234, 246);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, Color32::from_rgb(30, 102, 200));
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, Color32::from_rgb(16, 20, 28));

    visuals
}

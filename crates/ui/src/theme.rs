use gpui::{App, Hsla, Pixels, Window, px, rgb};
use gpui_component::{Theme, ThemeMode};
pub use xfm_core::ThemeChoice as Appearance;

pub const BODY_TEXT: Pixels = px(13.);
pub const SMALL_TEXT: Pixels = px(11.);
pub const FONT: &str = ".SystemUIFont";
pub const ROW: Pixels = px(26.);
pub const MENU: Pixels = px(28.);
// 弹出菜单行间距为 2px, 行距与文件右键菜单对齐
pub const POPUP_ITEM_HEIGHT: Pixels = px(24.);
pub const TOOLBAR: Pixels = px(42.);
pub const TAB_BAR: Pixels = px(35.);
pub const TAB_HEIGHT: Pixels = px(30.);
pub const ADDRESS: Pixels = px(34.);
pub const SEARCH_MIN: u16 = 176;
pub const SEARCH_MAX: u16 = 800;
pub const FOOTER: Pixels = px(26.);
pub const INSET: Pixels = px(12.);
pub const GAP: Pixels = px(6.);
pub const RADIUS: Pixels = px(4.);
pub const DIVIDER: Pixels = px(6.);
pub const MIN_PANE: f32 = 350.;
pub const MIN_SIDEBAR: f32 = 136.;
pub const SETTINGS_NAV: Pixels = px(156.);
pub const SETTINGS_PADDING: Pixels = px(20.);
pub const SETTINGS_TITLE: Pixels = px(19.);

// 让容量,进度和播放时间就地更新, 保留系统字体及其中文回退
pub fn numeric_font() -> gpui::Font {
    static FONT_WITH_NUMBERS: std::sync::LazyLock<gpui::Font> = std::sync::LazyLock::new(|| {
        let mut font = gpui::font(FONT);
        font.features = gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]));
        font
    });
    FONT_WITH_NUMBERS.clone()
}

pub trait AppearanceExt {
    fn label(self) -> &'static str;
    fn apply(self, window: &mut Window, cx: &mut App);
}

impl AppearanceExt for Appearance {
    fn label(self) -> &'static str {
        match self {
            Self::System => xfm_core::tr("跟随系统"),
            Self::Light => xfm_core::tr("浅色"),
            Self::Dark => xfm_core::tr("深色"),
        }
    }

    fn apply(self, window: &mut Window, cx: &mut App) {
        let mode = match self {
            Self::System => window.appearance().into(),
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        };
        Theme::change(mode, Some(window), cx);
        let p = Palette::new(mode.is_dark());
        let theme = Theme::global_mut(cx);
        theme.font_family = FONT.into();
        theme.radius = RADIUS;
        theme.background = p.canvas;
        theme.foreground = p.text;
        theme.muted_foreground = p.muted;
        theme.border = p.border;
        theme.input = p.border;
        theme.ring = p.accent;
        theme.primary = p.accent;
        theme.primary_foreground = p.canvas;
        theme.primary_hover = p.primary_hover;
        theme.primary_active = p.primary_pressed;
        // 工具栏和分段按钮的选中态共用 secondary_active
        theme.secondary = p.inactive_selected;
        theme.secondary_foreground = p.text;
        theme.secondary_hover = p.button_hover;
        theme.secondary_active = p.button_selected;
        theme.accent = p.hover;
        theme.accent_foreground = p.text;
        theme.popover = p.canvas;
        theme.popover_foreground = p.text;
        theme.tab_bar = p.chrome;
        theme.tab = p.chrome;
        theme.tab_active = p.canvas;
        theme.tab_active_foreground = p.text;
        theme.tab_foreground = p.muted;
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: Hsla,
    pub chrome: Hsla,
    pub sidebar: Hsla,
    pub header: Hsla,
    pub alternate: Hsla,
    pub border: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    primary_hover: Hsla,
    primary_pressed: Hsla,
    button_hover: Hsla,
    button_selected: Hsla,
    pub selected: Hsla,
    pub inactive_selected: Hsla,
    pub hover: Hsla,
    pub folder: Hsla,
    pub image: Hsla,
    pub archive: Hsla,
    pub code: Hsla,
    pub error: Hsla,
}

impl Palette {
    pub(crate) fn selected_tab_background(self, vertical: bool, active: bool) -> Hsla {
        if !vertical {
            self.canvas
        } else if active {
            self.selected
        } else {
            self.inactive_selected
        }
    }

    pub fn tab_color(self, color: xfm_core::TabColor) -> Hsla {
        use xfm_core::TabColor::*;
        let dark = self.canvas.l < 0.5;
        let (light, night) = match color {
            Default => return self.folder,
            Red => (0xca3844, 0xff7c84),
            Orange => (0xb95709, 0xffab52),
            Green => (0x158243, 0x61d68d),
            Teal => (0x007d84, 0x4bd5d1),
            Blue => (0x2469cf, 0x76b2ff),
            Purple => (0x7a45be, 0xbf99ff),
            Pink => (0xb83282, 0xff92c9),
        };
        rgb(if dark { night } else { light }).into()
    }
    pub fn new(dark: bool) -> Self {
        let color = |light, dark_color| Hsla::from(rgb(if dark { dark_color } else { light }));
        Self {
            canvas: color(0xffffff, 0x161c25),
            chrome: color(0xf2f5f9, 0x202834),
            sidebar: color(0xeef2f7, 0x1b2330),
            header: color(0xf6f8fb, 0x242d3a),
            alternate: color(0xf8fafc, 0x1a212c),
            border: color(0xd4dce7, 0x354254),
            line: color(0xe9eef4, 0x283342),
            text: color(0x172538, 0xe3eaf3),
            muted: color(0x52647b, 0xa9b9cd),
            accent: color(0x195db3, 0x88b8ff),
            primary_hover: color(0x144f9e, 0xa2caff),
            primary_pressed: color(0x11417e, 0x70a7f5),
            button_hover: color(0xd8e6f7, 0x364a62),
            button_selected: color(0xc6dfff, 0x284e78),
            selected: color(0xdbeaff, 0x213c60),
            inactive_selected: color(0xe9eef5, 0x2b3748),
            hover: color(0xe8f0fa, 0x29384b),
            folder: color(0x946107, 0xefc671),
            image: color(0x20756c, 0x77cfc1),
            archive: color(0x7453a1, 0xbc9ce6),
            code: color(0x326aab, 0x8ebefa),
            error: color(0xa12828, 0xff9d91),
        }
    }
}

#[test]
fn horizontal_tabs_match_the_address_bar_in_both_panes() {
    for dark in [false, true] {
        let p = Palette::new(dark);
        assert_eq!(p.selected_tab_background(false, true), p.canvas);
        assert_eq!(p.selected_tab_background(false, false), p.canvas);
        assert_eq!(p.selected_tab_background(true, true), p.selected);
        assert_eq!(p.selected_tab_background(true, false), p.inactive_selected);
    }
}

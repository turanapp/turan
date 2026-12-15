use gpui::{App, Global, Window};
use gpui_component::{Theme, ThemeMode};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};
use objc2_foundation::{NSArray, NSString, NSUserDefaults};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Dark,
    Light,
}

impl Global for Appearance {}

impl Appearance {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn select(self, cx: &mut App) {
        if self == *cx.global::<Self>() {
            return;
        }

        let value = NSString::from_str(self.label());
        // NSString is a property-list value supported by NSUserDefaults.
        unsafe {
            NSUserDefaults::standardUserDefaults()
                .setObject_forKey(Some(&value), &preference_key());
        }
        self.apply(cx);
        cx.refresh_windows();
    }

    fn apply(self, cx: &mut App) {
        cx.set_global(self);
        let native = unsafe {
            match self {
                Self::System => None,
                Self::Dark => NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua),
                Self::Light => NSAppearance::appearanceNamed(NSAppearanceNameAqua),
            }
        };
        application().setAppearance(native.as_deref());
        match self {
            Self::System => sync_system(cx),
            Self::Dark => Theme::change(ThemeMode::Dark, None, cx),
            Self::Light => Theme::change(ThemeMode::Light, None, cx),
        }
        apply_component_theme(cx);
    }
}

fn preference_key() -> objc2::rc::Retained<NSString> {
    NSString::from_str("TuranAppearance")
}

fn application() -> objc2::rc::Retained<NSApplication> {
    NSApplication::sharedApplication(MainThreadMarker::new().expect("GPUI runs on the main thread"))
}

pub fn init(cx: &mut App) {
    let value = NSUserDefaults::standardUserDefaults().stringForKey(&preference_key());
    let appearance = match value.as_deref().map(ToString::to_string).as_deref() {
        Some("Dark") => Appearance::Dark,
        Some("Light") => Appearance::Light,
        _ => Appearance::default(),
    };
    appearance.apply(cx);
}

pub fn observe(window: &Window, cx: &mut App) {
    sync_system(cx);
    window
        .observe_window_appearance(|_, cx| sync_system(cx))
        .detach();
}

fn sync_system(cx: &mut App) {
    if *cx.global::<Appearance>() != Appearance::System {
        return;
    }

    let dark = unsafe {
        let names = NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]);
        application()
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names)
            .is_some_and(|name| &*name == NSAppearanceNameDarkAqua)
    };
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
        apply_component_theme(cx);
        cx.refresh_windows();
    }
}

fn apply_component_theme(cx: &mut App) {
    let palette = Palette::current(cx);
    let theme = Theme::global_mut(cx);
    // Root stays transparent; each screen and component supplies a surface.
    theme.colors.background = gpui::transparent_black();
    theme.radius = gpui::px(10.);
    theme.radius_lg = gpui::px(14.);
    let colors = &mut theme.colors;
    colors.foreground = gpui::rgb(palette.text).into();
    colors.muted_foreground = gpui::rgb(palette.muted).into();
    colors.border = palette.divider();
    colors.input = palette.divider();
    colors.accent = palette.surface(palette.selected);
    colors.accent_foreground = gpui::rgb(palette.text).into();
    colors.caret = gpui::rgb(palette.accent).into();
    colors.primary = palette.surface(palette.button);
    colors.primary_hover = palette.surface(palette.button_hover);
    colors.primary_active = palette.surface(palette.selected);
    colors.primary_foreground = gpui::rgb(palette.text).into();
    colors.secondary = palette.surface(palette.raised);
    colors.secondary_hover = palette.surface(palette.hover);
    colors.secondary_active = palette.surface(palette.selected);
    colors.secondary_foreground = gpui::rgb(palette.text).into();
    colors.muted = palette.surface(palette.inset);
    colors.selection = palette.surface(palette.selected);
    colors.ring = gpui::Hsla::from(gpui::rgb(palette.accent)).opacity(0.45);
    // Floating menus need a stronger surface than the main glass panel.
    colors.popover = gpui::Hsla::from(gpui::rgb(palette.card)).opacity(0.96);
    colors.popover_foreground = gpui::rgb(palette.text).into();
    colors.list = gpui::transparent_black();
    colors.list_hover = palette.surface(palette.hover);
    colors.list_active = palette.surface(palette.selected);
    colors.list_active_border = palette.divider();
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub border: u32,
    pub background: u32,
    pub sidebar: u32,
    pub card: u32,
    pub raised: u32,
    pub inset: u32,
    pub selected: u32,
    pub hover: u32,
    pub selection_border: u32,
    pub button: u32,
    pub button_hover: u32,
    pub success: u32,
    pub error: u32,
    pub danger_background: u32,
    pub track: u32,
    pub cpu: u32,
    pub memory: u32,
    pub disk: u32,
}

impl Palette {
    pub fn current(cx: &App) -> Self {
        if Theme::global(cx).is_dark() {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }

    /// Shared translucent surfaces for every module; semantic colors stay solid.
    pub fn surface(self, color: u32) -> gpui::Hsla {
        let dark = self.background == Self::DARK.background;
        let alpha = if color == self.background {
            if dark { 0.28 } else { 0.20 }
        } else if color == self.sidebar {
            0.38
        } else if color == self.button_hover {
            0.75
        } else if color == self.selected || color == self.button {
            0.65
        } else if color == self.inset {
            0.32
        } else if color == self.card {
            if dark { 0.42 } else { 0.58 }
        } else {
            0.35
        };
        gpui::Hsla::from(gpui::rgb(color)).opacity(alpha)
    }

    pub fn divider(self) -> gpui::Hsla {
        gpui::Hsla::from(gpui::rgb(self.border)).opacity(0.25)
    }

    const DARK: Self = Self {
        text: 0xf4f5f7,
        muted: 0xb1b4bd,
        accent: 0xb7d6ff,
        border: 0x70757f,
        background: 0x17191e,
        sidebar: 0x1b1d23,
        card: 0x30333b,
        raised: 0x454a54,
        inset: 0x15171c,
        selected: 0x505764,
        hover: 0x454a54,
        selection_border: 0xe0e5ee,
        button: 0x53647c,
        button_hover: 0x657791,
        success: 0x9edbbb,
        error: 0xffabab,
        danger_background: 0x692e3b,
        track: 0x30384b,
        cpu: 0xabb6ff,
        memory: 0x8fe6c2,
        disk: 0xa9d5ff,
    };

    const LIGHT: Self = Self {
        text: 0x202126,
        muted: 0x606570,
        accent: 0x1468cf,
        border: 0xa6adb9,
        background: 0xf5f6f8,
        sidebar: 0xe9edf2,
        card: 0xffffff,
        raised: 0xe0e5ed,
        inset: 0xdce1e8,
        selected: 0xd5dce6,
        hover: 0xdde1e7,
        selection_border: 0x929cab,
        button: 0xc8d7eb,
        button_hover: 0xb4c9e4,
        success: 0x216346,
        error: 0xa22536,
        danger_background: 0xf9dce1,
        track: 0xdce2ef,
        cpu: 0x5668bc,
        memory: 0x237c60,
        disk: 0x2863a3,
    };
}

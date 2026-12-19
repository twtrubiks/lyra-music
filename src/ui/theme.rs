//! The colours of the app: a dark navy surface with one orange accent.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, SharedString, rgb, rgba};

pub fn background() -> Rgba {
    rgb(0x001a_1a2e)
}

/// Sidebar and player bar.
pub fn panel() -> Rgba {
    rgb(0x000f_0f23)
}

pub fn border() -> Rgba {
    rgb(0x002a_2a4a)
}

pub fn popover() -> Rgba {
    rgb(0x001e_1e3a)
}

pub fn accent() -> Rgba {
    rgb(0x00e2_603a)
}

/// The accent as a translucent wash, `alpha` in 0..=255.
pub fn accent_wash(alpha: u32) -> Rgba {
    rgba(0xe260_3a00 | alpha)
}

pub fn text() -> Rgba {
    rgb(0x00ee_eeee)
}

pub fn text_secondary() -> Rgba {
    rgb(0x00aa_aaaa)
}

pub fn text_muted() -> Rgba {
    rgb(0x0088_8888)
}

pub fn text_faint() -> Rgba {
    rgb(0x0055_5555)
}

pub fn row_hover() -> Rgba {
    rgba(0xffff_ff0a)
}

pub fn cover_placeholder() -> Rgba {
    rgb(0x0016_213e)
}

pub fn danger() -> Rgba {
    rgb(0x00e7_4c3c)
}

/// Make the component library's dark theme match the app's palette.
pub fn apply(cx: &mut App) {
    name_fonts(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        let accent: Hsla = accent().into();
        let white: Hsla = rgb(0x00ff_ffff).into();
        theme.background = background().into();
        theme.foreground = text().into();
        theme.border = border().into();
        theme.input = rgb(0x003a_3a5a).into();
        theme.popover = popover().into();
        theme.popover_foreground = text().into();
        theme.muted = rgb(0x0024_2444).into();
        theme.muted_foreground = text_muted().into();
        theme.primary = accent;
        theme.primary_hover = rgb(0x00f0_7050).into();
        theme.primary_active = rgb(0x00c8_502e).into();
        theme.primary_foreground = white;
        theme.button_primary = accent;
        theme.button_primary_hover = rgb(0x00f0_7050).into();
        theme.button_primary_active = rgb(0x00c8_502e).into();
        theme.button_primary_foreground = white;
        theme.accent = accent_wash(0x26).into();
        theme.accent_foreground = text().into();
        theme.secondary = rgb(0x0024_2444).into();
        theme.secondary_hover = rgb(0x002e_2e52).into();
        theme.secondary_foreground = text().into();
        theme.ring = accent;
        theme.caret = accent;
        theme.selection = accent_wash(0x55).into();
        theme.slider_bar = accent;
        theme.slider_thumb = white;
        theme.scrollbar_thumb = rgb(0x0033_3355).into();
        theme.scrollbar_thumb_hover = rgb(0x0055_5577).into();
        theme.danger = danger().into();
    });
}

/// UI families to use, most preferred first. These are the Linux entries of
/// GPUI's own fallback stack, so the text looks the same as it would have.
const UI_FONTS: &[&str] = &[
    "Noto Sans",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "DejaVu Sans",
];
const MONO_FONTS: &[&str] = &["Noto Sans Mono", "Liberation Mono", "Ubuntu Mono"];

/// Name installed fonts on the theme instead of leaving its defaults.
///
/// The default UI family is a virtual name that GPUI maps, on Linux, to a
/// font most desktops do not ship; it then falls back and logs a warning.
/// A theme that names its UI font is never asked to resolve the virtual one.
/// Nothing is named when none of the candidates is installed, which leaves
/// GPUI's own fallback in charge.
fn name_fonts(cx: &mut App) {
    let installed = cx.text_system().all_font_names();
    let pick = |wanted: &[&str]| {
        wanted
            .iter()
            .find(|family| installed.iter().any(|name| name == *family))
            .map(|family| SharedString::from(*family))
    };
    let (ui, mono) = (pick(UI_FONTS), pick(MONO_FONTS));
    Theme::update(cx, |theme| {
        if let Some(family) = ui {
            theme.font_family = family;
        }
        if let Some(family) = mono {
            theme.mono_font_family = family;
        }
    });
}

//! Shared look: the dark theme and small building blocks every view uses
//! (section labels, pills, empty, loading and error states). Colours follow
//! the board SPA's zinc and emerald palette.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{
    App, ClickEvent, Div, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled,
    Window, div, px, rgba,
};

pub mod time;

/// Fixed hues for status colours, independent of the theme.
pub mod hue {
    use gpui_kit::{Hsla, rgb};

    pub fn zinc(shade: u16) -> Hsla {
        rgb(match shade {
            50 => 0xfafafa,
            100 => 0xf4f4f5,
            200 => 0xe4e4e7,
            300 => 0xd4d4d8,
            400 => 0xa1a1aa,
            500 => 0x71717a,
            600 => 0x52525b,
            700 => 0x3f3f46,
            800 => 0x27272a,
            900 => 0x18181b,
            _ => 0x09090b,
        })
        .into()
    }
    pub fn emerald() -> Hsla {
        rgb(0x34d399).into()
    }
    pub fn amber() -> Hsla {
        rgb(0xfbbf24).into()
    }
    pub fn rose() -> Hsla {
        rgb(0xfb7185).into()
    }
    pub fn sky() -> Hsla {
        rgb(0x38bdf8).into()
    }
    pub fn violet() -> Hsla {
        rgb(0xa78bfa).into()
    }
    pub fn orange() -> Hsla {
        rgb(0xfb923c).into()
    }
}

/// The family GPUI draws `.SystemUIFont` with on macOS.
const UI_FONT: &str = ".AppleSystemUIFont";
const MONO_FONT: &str = "Menlo";
/// Held only while components initialize; see [`preinit`].
const PLACEHOLDER_MONO: &str = "Monaco";

/// Call before `gpui_kit::init`. Naming the theme's fonts up front keeps
/// gpui-component from enumerating every installed font at launch (about
/// 70 ms on macOS) to confirm the platform defaults exist: both families
/// below ship with macOS.
pub fn preinit(cx: &mut App) {
    let mut theme = Theme::default();
    theme.font_family = UI_FONT.into();
    theme.mono_font_family = PLACEHOLDER_MONO.into();
    cx.set_global(theme);
}

/// Call after `gpui_kit::init`: the dark theme with the board's palette.
pub fn init(cx: &mut App) {
    let registry = ThemeRegistry::global(cx);
    let (light, dark) = (
        registry.default_light_theme().clone(),
        registry.default_dark_theme().clone(),
    );
    {
        let theme = Theme::global_mut(cx);
        theme.light_theme = light;
        theme.dark_theme = dark;
    }
    Theme::change(ThemeMode::Dark, None, cx);
    let theme = Theme::global_mut(cx);
    // Set directly: a font edit through `Theme::update` would run the probe.
    theme.mono_font_family = MONO_FONT.into();
    theme.background = hue::zinc(950);
    theme.sidebar = hue::zinc(950);
    theme.border = hue::zinc(800);
    theme.foreground = hue::zinc(200);
    theme.muted_foreground = hue::zinc(500);
    theme.primary = hue::emerald();
    theme.accent = rgba(0x34d39926).into();
    theme.accent_foreground = hue::zinc(100);
    theme.ring = rgba(0x34d39980).into();
}

/// The uppercase label above a section ("PROJECT", "AGENT").
pub fn section_label(text: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hue::zinc(400))
        .child(text.into().to_uppercase())
}

/// A page's top bar: title on the left, `right` on the right.
pub fn page_header(title: impl Into<SharedString>, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(48.))
        .px_4()
        .border_b_1()
        .border_color(hue::zinc(800))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hue::zinc(100))
                .child(title.into()),
        )
        .child(right)
}

/// A small rounded label in `color`, on a 15 % tint of it.
pub fn pill(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .px_1p5()
        .py(px(1.))
        .rounded_sm()
        .text_xs()
        .text_color(color)
        .bg(color.opacity(0.15))
        .border_1()
        .border_color(color.opacity(0.35))
        .child(text.into())
}

/// Centered muted text for an empty list.
pub fn empty(text: impl Into<SharedString>) -> Div {
    div()
        .p_6()
        .text_sm()
        .text_color(hue::zinc(500))
        .child(text.into())
}

pub fn loading(text: impl Into<SharedString>) -> Div {
    empty(text)
}

/// The error state: the kernel's error text and a retry button.
pub fn error_state(
    text: impl Into<SharedString>,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .p_6()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_sm().text_color(hue::rose()).child(text.into()))
        .child(
            div().child(
                Button::new("retry")
                    .label("Retry")
                    .ghost()
                    .on_click(on_retry),
            ),
        )
}

/// "kernel starting" until the first successful request.
pub fn kernel_starting() -> Div {
    empty("Kernel starting…")
}

/// `/Users/<name>/rest` → `~/rest`, for display only.
pub fn shorten_home(dir: &str) -> String {
    for root in ["/Users/", "/home/"] {
        if let Some(rest) = dir.strip_prefix(root) {
            return match rest.find('/') {
                Some(i) => format!("~{}", &rest[i..]),
                None => "~".into(),
            };
        }
    }
    dir.to_string()
}

/// Muted foreground colour from the active theme.
pub fn muted(cx: &App) -> Hsla {
    cx.theme().muted_foreground
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn the_theme_is_dark_with_named_fonts(cx: &mut gpui_kit::TestAppContext) {
        crate::testing::init(
            cx,
            std::sync::Arc::new(crate::kernel::fake::FakeKernel::new()),
        );
        cx.update(|cx| {
            let t = cx.theme();
            assert!(t.mode.is_dark());
            assert_eq!(t.font_family.as_ref(), UI_FONT);
            assert_eq!(t.mono_font_family.as_ref(), MONO_FONT);
            assert_eq!(t.background, hue::zinc(950));
            assert_eq!(t.primary, hue::emerald());
        });
    }

    #[test]
    fn shortens_home_dirs() {
        assert_eq!(shorten_home("/Users/me/work/api"), "~/work/api");
        assert_eq!(shorten_home("/home/me"), "~");
        assert_eq!(shorten_home("/opt/x"), "/opt/x");
    }
}

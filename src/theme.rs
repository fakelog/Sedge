//! Product tokens are registered as complete light/dark variants; widgets use
//! Kit's semantic roles, so focus, menus and Base painting share the same colors.
use gpui_kit::{
    component::{ActiveTheme, Theme, ThemeMode, ThemeRegistry, h_flex},
    *,
};

pub(crate) fn init(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(include_str!("../assets/sedge-theme.json"))
        .expect("embedded Sedge theme");
    let registry = ThemeRegistry::global(cx);
    let light = registry.themes()["Sedge Light"].clone();
    let dark = registry.themes()["Sedge Dark"].clone();
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    Theme::change(ThemeMode::from(cx.window_appearance()), None, cx);
}

/// Sedge's two logical typography scales. Kit's Root uses Theme.font_size as
/// the window rem size on every frame, so the same scale also reaches native
/// controls and rem-based layout. This is not the platform/device pixel scale.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InterfaceScale {
    #[default]
    Standard,
    Large,
}
impl InterfaceScale {
    pub(crate) const CHOICES: [Self; 2] = [Self::Standard, Self::Large];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Standard => "Default (100%)",
            Self::Large => "Large (125%)",
        }
    }

    pub(crate) fn accessibility_label(self) -> &'static str {
        match self {
            Self::Standard => "Default interface size (100%)",
            Self::Large => "Large interface size (125%)",
        }
    }

    pub(crate) fn current(cx: &App) -> Self {
        if cx.theme().font_size == Self::Large.font_size() {
            Self::Large
        } else {
            Self::Standard
        }
    }

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Standard => 0,
            Self::Large => 1,
        }
    }

    fn factor(self) -> f32 {
        match self {
            Self::Standard => 1.,
            Self::Large => 1.25,
        }
    }

    fn font_size(self) -> Pixels {
        // Matches the pinned Kit default and both shipped Sedge palettes.
        px(16. * self.factor())
    }

    pub(crate) fn apply(self, cx: &mut App) {
        Theme::update(cx, |theme| {
            theme.font_size = self.font_size();
            theme.mono_font_size = px(13. * self.factor());
        });
    }
}

pub(crate) fn mark(size: Pixels, cx: &App) -> impl IntoElement {
    h_flex()
        .size(size)
        .flex_shrink_0()
        .justify_center()
        .items_center()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().primary)
        .text_color(cx.theme().primary_foreground)
        .child(
            svg()
                .data(include_bytes!("../assets/sedge-glyph.svg"))
                .text_color(cx.theme().primary_foreground)
                .size(size * 0.75),
        )
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Theme, ThemeMode, init};
    use gpui_kit::{Hsla, Rgba, TestAppContext};

    fn luminance(color: Hsla) -> f32 {
        let Rgba { r, g, b, .. } = color.into();
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let a = luminance(a);
        let b = luminance(b);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[gpui_kit::test]
    fn both_registered_palettes_keep_essential_roles_readable(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(init);
        for (mode, name) in [
            (ThemeMode::Light, "Sedge Light"),
            (ThemeMode::Dark, "Sedge Dark"),
            (ThemeMode::Light, "Sedge Light"),
        ] {
            cx.update(|cx| {
                Theme::change(mode, None, cx);
                let t = Theme::global(cx);
                assert_eq!(t.theme_name().as_ref(), name);
                for (fg, bg) in [
                    (t.foreground, t.background),
                    (t.primary_foreground, t.primary),
                    (t.primary_foreground, t.primary_hover),
                    (t.primary_foreground, t.primary_active),
                    (t.muted_foreground, t.background),
                    (t.muted_foreground, t.muted),
                    (t.muted_foreground, t.list_active),
                    (t.muted_foreground, t.sidebar),
                    (t.secondary_foreground, t.muted),
                    (t.accent_foreground, t.accent),
                ] {
                    assert!(
                        contrast(fg, bg) >= 4.5,
                        "essential text must be readable in {name}"
                    );
                }
                for token in [
                    t.tokens.button_danger,
                    t.tokens.button_danger_hover,
                    t.tokens.button_danger_active,
                ] {
                    let bg = token
                        .background
                        .as_solid()
                        .expect("opaque, solid danger button fill");
                    assert_eq!(bg.a, 1.);
                    assert_eq!(t.button_danger_foreground.a, 1.);
                    assert!(
                        contrast(t.button_danger_foreground, bg) >= 4.5,
                        "danger button in {name}"
                    );
                }
                assert!(contrast(t.ring, t.background) >= 3.0);
                assert_eq!(
                    gpui_kit::base::Theme::global(cx).tokens.colors.primary,
                    t.primary
                );
            });
        }
    }
}

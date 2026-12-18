//! Terminal palettes resolved without reading from the terminal input stream.

use mystocks_application::ui::{ChartStyle, FloatingStyle, Tone};
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ThemePreference {
    #[default]
    Auto,
    Light,
    Dark,
    Custom,
}

/// Capture before starting the event loop. Unknown terminal colors remain Reset;
/// the RGB fallback is used only to composite alpha and choose contrasting accents.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ThemeEnvironment {
    pub no_color: bool,
    pub background: Option<(u8, u8, u8)>,
}

impl ThemeEnvironment {
    pub fn capture() -> Self {
        Self::from_values(
            std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()),
            std::env::var("COLORFGBG").ok().as_deref(),
        )
    }

    fn from_values(no_color: bool, colorfgbg: Option<&str>) -> Self {
        let background = colorfgbg
            .and_then(|value| value.rsplit(';').next())
            .and_then(|value| value.parse::<u8>().ok())
            .map(indexed_rgb);
        Self {
            no_color,
            background,
        }
    }

    pub fn resolve(
        self,
        preference: ThemePreference,
        colors_enabled: bool,
        bold: bool,
        custom: &FloatingStyle,
    ) -> Theme {
        let terminal_surface = self.background.unwrap_or((18, 18, 18));
        let surface = match preference {
            ThemePreference::Auto => terminal_surface,
            ThemePreference::Light => (250, 250, 250),
            ThemePreference::Dark => (18, 18, 18),
            ThemePreference::Custom => composite(custom.background, terminal_surface),
        };
        let light = luminance(surface) > 0.45;
        let mut theme = Theme {
            preference,
            enabled: colors_enabled && !self.no_color,
            bold,
            surface,
            foreground: if light {
                Color::Rgb(32, 32, 32)
            } else {
                Color::Rgb(238, 238, 238)
            },
            background: rgb(surface),
            muted: if light {
                Color::Rgb(92, 92, 92)
            } else {
                Color::Rgb(158, 158, 158)
            },
            accent: if light {
                Color::Rgb(0, 86, 166)
            } else {
                Color::Rgb(96, 192, 255)
            },
            warning: if light {
                Color::Rgb(145, 82, 0)
            } else {
                Color::Rgb(255, 204, 80)
            },
            up: if light {
                Color::Rgb(180, 24, 32)
            } else {
                Color::Rgb(255, 96, 96)
            },
            down: if light {
                Color::Rgb(0, 113, 57)
            } else {
                Color::Rgb(80, 210, 120)
            },
            flat: Color::Reset,
            grid: if light {
                Color::Rgb(195, 195, 195)
            } else {
                Color::Rgb(72, 72, 72)
            },
        };
        if preference == ThemePreference::Auto {
            theme.foreground = Color::Reset;
            theme.background = Color::Reset;
        } else if preference == ThemePreference::Custom {
            theme.foreground = rgb(composite(custom.foreground, surface));
            theme.up = rgb(composite(custom.up, surface));
            theme.down = rgb(composite(custom.down, surface));
            theme.grid = rgb(composite(custom.grid, surface));
        }
        theme.flat = if preference == ThemePreference::Custom {
            rgb(composite(custom.flat, surface))
        } else {
            theme.foreground
        };
        theme
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Theme {
    preference: ThemePreference,
    pub enabled: bool,
    pub bold: bool,
    surface: (u8, u8, u8),
    pub foreground: Color,
    pub background: Color,
    pub muted: Color,
    pub accent: Color,
    pub warning: Color,
    pub up: Color,
    pub down: Color,
    pub flat: Color,
    pub grid: Color,
}

impl Theme {
    pub fn color(self, color: Color) -> Color {
        if self.enabled { color } else { Color::Reset }
    }

    pub fn base(self) -> Style {
        Style::default()
            .fg(self.color(self.foreground))
            .bg(self.color(self.background))
    }

    pub fn text(self, color: Color) -> Style {
        self.base().fg(self.color(color))
    }

    pub fn heading(self) -> Style {
        if self.bold {
            self.text(self.accent).add_modifier(Modifier::BOLD)
        } else {
            self.text(self.accent)
        }
    }

    pub fn selected(self) -> Style {
        self.base().add_modifier(Modifier::REVERSED)
    }

    pub fn tone(self, tone: Tone) -> Style {
        self.text(match tone {
            Tone::Up => self.up,
            Tone::Down => self.down,
            Tone::Muted => self.muted,
            Tone::Warning => self.warning,
            Tone::Neutral => self.flat,
        })
    }

    pub fn chart(self, custom: &ChartStyle) -> ChartPalette {
        let surface = if self.preference == ThemePreference::Custom {
            composite(custom.background, self.surface)
        } else {
            self.surface
        };
        let color = |rgba| self.color(rgb(composite(rgba, surface)));
        let custom_theme = self.preference == ThemePreference::Custom;
        ChartPalette {
            enabled: self.enabled,
            surface,
            foreground: if custom_theme {
                color(custom.foreground)
            } else {
                self.color(self.foreground)
            },
            background: if custom_theme {
                self.color(rgb(surface))
            } else {
                self.color(self.background)
            },
            price: if custom_theme {
                color(custom.price)
            } else {
                self.color(self.accent)
            },
            average: if custom_theme {
                color(custom.average)
            } else {
                self.color(self.warning)
            },
            up: if custom_theme {
                color(custom.up)
            } else {
                self.color(self.up)
            },
            down: if custom_theme {
                color(custom.down)
            } else {
                self.color(self.down)
            },
            cost: if custom_theme {
                color(custom.cost)
            } else {
                self.color(self.accent)
            },
            grid: if custom_theme {
                color(custom.grid)
            } else {
                self.color(self.grid)
            },
            reference: self.color(self.muted),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ChartPalette {
    pub enabled: bool,
    surface: (u8, u8, u8),
    pub foreground: Color,
    pub background: Color,
    pub price: Color,
    pub average: Color,
    pub up: Color,
    pub down: Color,
    pub cost: Color,
    pub grid: Color,
    pub reference: Color,
}

impl ChartPalette {
    pub fn style(self) -> Style {
        Style::default().fg(self.foreground).bg(self.background)
    }

    pub fn indicator(self, color: Color) -> Color {
        if !self.enabled {
            return Color::Reset;
        }
        let Color::Rgb(r, g, b) = color else {
            return color;
        };
        let light_surface = luminance(self.surface) > 0.45;
        let value = luminance((r, g, b));
        if light_surface && value > 0.45 {
            Color::Rgb(r / 2, g / 2, b / 2)
        } else if !light_surface && value < 0.15 {
            Color::Rgb(
                r.saturating_add(80),
                g.saturating_add(80),
                b.saturating_add(80),
            )
        } else {
            color
        }
    }
}

fn rgb((r, g, b): (u8, u8, u8)) -> Color {
    Color::Rgb(r, g, b)
}

fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
    (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0
}

fn composite(rgba: u32, background: (u8, u8, u8)) -> (u8, u8, u8) {
    let [r, g, b, alpha] = rgba.to_be_bytes();
    let blend = |source, destination| {
        ((u32::from(source) * u32::from(alpha)
            + u32::from(destination) * (255 - u32::from(alpha))
            + 127)
            / 255) as u8
    };
    (
        blend(r, background.0),
        blend(g, background.1),
        blend(b, background.2),
    )
}

fn indexed_rgb(index: u8) -> (u8, u8, u8) {
    const ANSI: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (128, 0, 0),
        (0, 128, 0),
        (128, 128, 0),
        (0, 0, 128),
        (128, 0, 128),
        (0, 128, 128),
        (192, 192, 192),
        (128, 128, 128),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (0, 0, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    match index {
        0..=15 => ANSI[usize::from(index)],
        16..=231 => {
            let index = index - 16;
            let component = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
            (
                component(index / 36),
                component(index / 6 % 6),
                component(index % 6),
            )
        }
        _ => {
            let gray = 8 + (index - 232) * 10;
            (gray, gray, gray)
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn auto_preserves_defaults_and_uses_background_hint_for_accents() {
        let resolve = |hint| {
            ThemeEnvironment::from_values(false, hint).resolve(
                ThemePreference::Auto,
                true,
                false,
                &FloatingStyle::default(),
            )
        };
        let dark = resolve(Some("15;0"));
        let light = resolve(Some("0;15"));
        assert_eq!(dark.base().fg, Some(Color::Reset));
        assert_eq!(light.base().bg, Some(Color::Reset));
        assert_ne!(light.up, dark.up);
        assert_eq!(resolve(Some("invalid")).surface, (18, 18, 18));
        assert_eq!(resolve(Some("0;255")).surface, (238, 238, 238));
    }

    #[test]
    fn explicit_palettes_override_environment_and_no_color_overrides_all_palettes() {
        for preference in [
            ThemePreference::Auto,
            ThemePreference::Light,
            ThemePreference::Dark,
            ThemePreference::Custom,
        ] {
            let theme = ThemeEnvironment::from_values(true, Some("0;15")).resolve(
                preference,
                true,
                true,
                &FloatingStyle::default(),
            );
            assert_eq!(theme.base().fg, Some(Color::Reset));
            assert_eq!(theme.base().bg, Some(Color::Reset));
            assert_eq!(theme.tone(Tone::Up).fg, Some(Color::Reset));
            assert_eq!(theme.chart(&ChartStyle::default()).price, Color::Reset);
            assert!(theme.selected().add_modifier.contains(Modifier::REVERSED));
        }
        let light = ThemeEnvironment::from_values(false, Some("15;0")).resolve(
            ThemePreference::Light,
            true,
            false,
            &FloatingStyle::default(),
        );
        let dark = ThemeEnvironment::from_values(false, Some("0;15")).resolve(
            ThemePreference::Dark,
            true,
            false,
            &FloatingStyle::default(),
        );
        assert_eq!(light.background, Color::Rgb(250, 250, 250));
        assert_eq!(dark.background, Color::Rgb(18, 18, 18));
        assert!(!light.heading().add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn custom_alpha_composites_background_then_chart_strokes() {
        let mut custom = FloatingStyle::default();
        custom.background = 0x00000000;
        let theme = ThemeEnvironment::from_values(false, Some("0;15")).resolve(
            ThemePreference::Custom,
            true,
            false,
            &custom,
        );
        let mut chart = ChartStyle::default();
        chart.background = 0x00000080;
        chart.grid = 0xffffff50;
        let palette = theme.chart(&chart);
        assert_eq!(palette.background, Color::Rgb(127, 127, 127));
        assert_eq!(palette.grid, Color::Rgb(167, 167, 167));
        assert_eq!(composite(0xff000000, (10, 20, 30)), (10, 20, 30));
        assert_eq!(composite(0xff0000ff, (10, 20, 30)), (255, 0, 0));
    }
}

use ratatui::style::Color;
#[cfg(test)]
use ratatui::style::Style;

use crate::app::{AppMode, InputMode};
use crate::core::ai::chat::provider::Provider;
use crate::core::colors::{Rgb, Role, ThemeColors};

#[derive(Debug, Clone, PartialEq)]
pub struct LazaroboxTheme {
    pub bg_base: Color,
    pub bg_panel: Color,
    pub primary_cyan: Color,
    pub info_blue: Color,
    pub ai_purple: Color,
    pub success_green: Color,
    pub warning_orange: Color,
    pub error_red: Color,
    pub text_muted: Color,
    /// A light grey for what has no accent of its own. It is not in
    /// [`LazaroboxTheme::palette`], so the settings preview stays as it was.
    pub neutral: Color,
}

impl Default for LazaroboxTheme {
    fn default() -> Self {
        Self {
            bg_base: Color::from_u32(0x00181E24),
            bg_panel: Color::from_u32(0x00202831),
            primary_cyan: Color::from_u32(0x0000E5FF),
            info_blue: Color::from_u32(0x0089B4FA),
            ai_purple: Color::from_u32(0x00CBA6F7),
            success_green: Color::from_u32(0x00A6E3A1),
            warning_orange: Color::from_u32(0x00FAB387),
            error_red: Color::from_u32(0x00F38BA8),
            text_muted: Color::from_u32(0x006C7086),
            neutral: Color::from_u32(0x00CDD6F4),
        }
    }
}

/// The colors of the board's groups: blue, magenta and yellow, none of them
/// a red, orange or green that would read as a state.
const GROUPS: [(u8, u8, u8); 3] = [(0x69, 0x78, 0xFF), (0xF0, 0x3C, 0xF0), (0xFF, 0xF0, 0x00)];
/// The least CIE Lab distance (dE76) between a group color and a state color,
/// and between two group colors.
const GROUP_APART: f64 = 45.0;
/// The least contrast of a group color on the background.
const GROUP_CONTRAST: f64 = 4.5;

fn linear((r, g, b): (u8, u8, u8)) -> [f64; 3] {
    let lin = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    [lin(r), lin(g), lin(b)]
}

/// The relative luminance of an sRGB color.
fn glow(c: (u8, u8, u8)) -> f64 {
    let [r, g, b] = linear(c);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (x, y) = (glow(a), glow(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn lab(c: (u8, u8, u8)) -> [f64; 3] {
    let [r, g, b] = linear(c);
    let xyz = [
        (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047,
        0.2126 * r + 0.7152 * g + 0.0722 * b,
        (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883,
    ];
    let f = |t: f64| {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    let [x, y, z] = xyz.map(f);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// The CIE Lab distance between two colors.
fn delta(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (a, b) = (lab(a), lab(b));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

impl LazaroboxTheme {
    /// The colors a group of the board may take: the fixed ones that stay
    /// clear of this theme's state colors and read on its background. `[theme]`
    /// only takes `#RRGGBB`, so a color that is not RGB cannot be measured and
    /// leaves no group color.
    pub fn group_colors(&self) -> Vec<Color> {
        let states = [
            self.warning_orange,
            self.primary_cyan,
            self.error_red,
            self.success_green,
            self.text_muted,
        ];
        let rgb = |c: Color| match c {
            Color::Rgb(r, g, b) => Some((r, g, b)),
            _ => None,
        };
        let (Some(bg), Some(states)) = (
            rgb(self.bg_base),
            states.map(rgb).into_iter().collect::<Option<Vec<_>>>(),
        ) else {
            return Vec::new();
        };
        let free = |c: &&(u8, u8, u8)| {
            contrast(**c, bg) >= GROUP_CONTRAST
                && states.iter().all(|s| delta(**c, *s) >= GROUP_APART)
        };
        let mine = GROUPS.iter().filter(free);
        mine.map(|(r, g, b)| Color::Rgb(*r, *g, *b)).collect()
    }

    /// The default palette with the colors of `[theme]` over it.
    pub fn with_colors(colors: &ThemeColors) -> Self {
        let mut theme = Self::default();
        for role in Role::ALL {
            if let Some(Rgb(r, g, b)) = colors.get(role) {
                *theme.slot(role) = Color::Rgb(r, g, b);
            }
        }
        theme
    }

    /// The color that plays `role`.
    fn slot(&mut self, role: Role) -> &mut Color {
        match role {
            Role::Background => &mut self.bg_base,
            Role::Panel => &mut self.bg_panel,
            Role::Primary => &mut self.primary_cyan,
            Role::Info => &mut self.info_blue,
            Role::Ai => &mut self.ai_purple,
            Role::Success => &mut self.success_green,
            Role::Warning => &mut self.warning_orange,
            Role::Error => &mut self.error_red,
            Role::Muted => &mut self.text_muted,
            Role::Neutral => &mut self.neutral,
        }
    }

    /// Accent color of the status bar block for a view mode.
    pub fn accent(&self, mode: AppMode) -> Color {
        match mode {
            AppMode::Normal => self.primary_cyan,
            AppMode::AiChat => self.ai_purple,
            AppMode::Metrics => self.success_green,
            AppMode::Settings => self.warning_orange,
        }
    }

    /// Returns the status bar style for the active view mode.
    #[cfg(test)]
    pub fn mode_style(&self, mode: AppMode) -> Style {
        Style::default().bg(self.accent(mode)).fg(self.bg_base)
    }

    /// Accent color for an input mode, following the vim analogy:
    /// TERMINAL is insert (green), PREFIX and its groups are pending (orange),
    /// COPY is normal (cyan), RESIZE is purple and confirmations are warnings (red).
    pub fn input_accent(&self, mode: InputMode) -> Color {
        match mode {
            InputMode::Terminal => self.success_green,
            InputMode::Prefix | InputMode::Group(_) => self.warning_orange,
            InputMode::Copy(_) | InputMode::ChatCopy(_) => self.primary_cyan,
            InputMode::Resize => self.ai_purple,
            InputMode::Confirm(_) => self.error_red,
            InputMode::Menu | InputMode::Links | InputMode::Agents | InputMode::Tasks => {
                self.info_blue
            }
        }
    }

    /// Returns the status bar style for the active input mode.
    #[cfg(test)]
    pub fn input_mode_style(&self, mode: InputMode) -> Style {
        Style::default()
            .bg(self.input_accent(mode))
            .fg(self.bg_base)
    }

    /// The colour of a provider's glyph. The glyph and the label carry the
    /// meaning; the colour only helps.
    pub fn provider_color(&self, provider: Provider) -> Color {
        match provider {
            Provider::Anthropic => self.warning_orange,
            Provider::Google => self.info_blue,
            Provider::OpenAi => self.neutral,
            Provider::Local => self.ai_purple,
            Provider::Other => self.text_muted,
        }
    }

    /// Lists every theme color as `(name, hex, color)`, for previews. The hex
    /// label is derived from the color, so the two can never disagree.
    pub fn palette(&self) -> [(&'static str, String, Color); 8] {
        [
            ("bg_base", hex(self.bg_base), self.bg_base),
            ("bg_panel", hex(self.bg_panel), self.bg_panel),
            ("primary_cyan", hex(self.primary_cyan), self.primary_cyan),
            ("ai_purple", hex(self.ai_purple), self.ai_purple),
            ("success_green", hex(self.success_green), self.success_green),
            (
                "warning_orange",
                hex(self.warning_orange),
                self.warning_orange,
            ),
            ("error_red", hex(self.error_red), self.error_red),
            ("text_muted", hex(self.text_muted), self.text_muted),
        ]
    }
}

/// Formats a color as an uppercase `#RRGGBB` label.
///
/// Every theme color is `Color::Rgb`; any other variant falls back to its
/// `Display` name (e.g. `Red`) instead of panicking.
fn hex(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02X}{g:02X}{b:02X}"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Confirm;
    use crate::core::{
        copy::CopyState,
        prefix::{self, PREFIX_TREE, Step},
    };
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn group(c: char) -> InputMode {
        let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        match prefix::lookup(PREFIX_TREE, &key) {
            Step::Enter(group) => InputMode::Group(group),
            other => panic!("{c} is not a group: {other:?}"),
        }
    }

    #[test]
    fn default_colors_match_readme_hex_values() {
        let t = LazaroboxTheme::default();
        assert_eq!(t.bg_base, Color::from_u32(0x00181E24));
        assert_eq!(t.bg_panel, Color::from_u32(0x00202831));
        assert_eq!(t.primary_cyan, Color::from_u32(0x0000E5FF));
        assert_eq!(t.ai_purple, Color::from_u32(0x00CBA6F7));
        assert_eq!(t.success_green, Color::from_u32(0x00A6E3A1));
        assert_eq!(t.warning_orange, Color::from_u32(0x00FAB387));
        assert_eq!(t.error_red, Color::from_u32(0x00F38BA8));
        assert_eq!(t.text_muted, Color::from_u32(0x006C7086));
    }

    #[test]
    fn mode_style_maps_each_mode_to_its_accent_with_base_fg() {
        let t = LazaroboxTheme::default();
        let cases = [
            (AppMode::Normal, t.primary_cyan),
            (AppMode::AiChat, t.ai_purple),
            (AppMode::Metrics, t.success_green),
            (AppMode::Settings, t.warning_orange),
        ];
        for (mode, bg) in cases {
            let style = t.mode_style(mode);
            assert_eq!(style.bg, Some(bg), "bg for {mode:?}");
            assert_eq!(style.fg, Some(t.bg_base), "fg for {mode:?}");
        }
    }

    #[test]
    fn accent_maps_each_app_mode_to_its_palette_color() {
        let t = LazaroboxTheme::default();
        assert_eq!(t.accent(AppMode::Normal), t.primary_cyan);
        assert_eq!(t.accent(AppMode::AiChat), t.ai_purple);
        assert_eq!(t.accent(AppMode::Metrics), t.success_green);
        assert_eq!(t.accent(AppMode::Settings), t.warning_orange);
    }

    #[test]
    fn theme_is_debug_and_clone() {
        let t = LazaroboxTheme::default();
        let copy = t.clone();
        assert_eq!(copy.bg_base, t.bg_base);
        assert!(format!("{t:?}").contains("bg_base"));
    }

    #[test]
    fn input_mode_style_maps_each_mode_to_its_color_with_base_fg() {
        let t = LazaroboxTheme::default();
        let cases = [
            (InputMode::Terminal, t.success_green),
            (InputMode::Prefix, t.warning_orange),
            (InputMode::Copy(CopyState::default()), t.primary_cyan),
            (InputMode::Confirm(Confirm::Quit), t.error_red),
            (group('w'), t.warning_orange),
            (group('b'), t.warning_orange),
            (InputMode::Resize, t.ai_purple),
        ];
        for (mode, bg) in cases {
            let style = t.input_mode_style(mode);
            assert_eq!(style.bg, Some(bg), "bg for {mode:?}");
            assert_eq!(style.fg, Some(t.bg_base), "fg for {mode:?}");
            assert_eq!(t.input_accent(mode), bg, "accent for {mode:?}");
        }
    }

    // Spec: statusline MENU label and color; Mode color mapping includes MENU.
    #[test]
    fn info_blue_is_the_catppuccin_blue() {
        assert_eq!(
            LazaroboxTheme::default().info_blue,
            Color::from_u32(0x0089B4FA)
        );
    }

    #[test]
    fn menu_has_its_own_accent_distinct_from_every_other_mode() {
        let t = LazaroboxTheme::default();
        assert_eq!(t.input_accent(InputMode::Menu), t.info_blue);
        let style = t.input_mode_style(InputMode::Menu);
        assert_eq!(style.bg, Some(t.info_blue));
        assert_eq!(style.fg, Some(t.bg_base));
        let others = [
            InputMode::Terminal,
            InputMode::Prefix,
            InputMode::Copy(CopyState::default()),
            InputMode::Confirm(Confirm::Quit),
            group('w'),
            InputMode::Resize,
        ];
        for mode in others {
            assert_ne!(t.input_accent(mode), t.info_blue, "{mode:?}");
        }
    }

    fn rgb(color: Color) -> (u8, u8, u8) {
        let Color::Rgb(r, g, b) = color else {
            panic!("{color:?}")
        };
        (r, g, b)
    }

    fn states(t: &LazaroboxTheme) -> [Color; 5] {
        [
            t.warning_orange,
            t.primary_cyan,
            t.error_red,
            t.success_green,
            t.text_muted,
        ]
    }

    #[test]
    fn group_colors_keep_clear_of_the_state_colors_and_each_other() {
        let t = LazaroboxTheme::default();
        let colors = t.group_colors();
        assert_eq!(colors.len(), 3, "every one stays with the default theme");
        for c in &colors {
            for s in states(&t) {
                let d = delta(rgb(*c), rgb(s));
                assert!(d >= GROUP_APART, "{c:?} near {s:?}: {d}");
            }
        }
        for (n, a) in colors.iter().enumerate() {
            for b in &colors[n + 1..] {
                assert!(delta(rgb(*a), rgb(*b)) >= GROUP_APART, "{a:?} near {b:?}");
            }
        }
    }

    #[test]
    fn group_colors_are_legible_on_the_background() {
        let t = LazaroboxTheme::default();
        for c in t.group_colors() {
            let ratio = contrast(rgb(c), rgb(t.bg_base));
            assert!(ratio >= 4.5, "{c:?} contrast {ratio}");
        }
    }

    #[test]
    fn a_configured_state_color_drops_the_group_colors_it_comes_near() {
        let t = LazaroboxTheme {
            primary_cyan: Color::Rgb(0x69, 0x78, 0xFF),
            ..LazaroboxTheme::default()
        };
        let colors = t.group_colors();
        assert_eq!(colors.len(), 2);
        assert!(!colors.contains(&Color::Rgb(0x69, 0x78, 0xFF)));
    }

    #[test]
    fn a_light_background_drops_the_colors_it_cannot_carry() {
        let t = LazaroboxTheme {
            bg_base: Color::Rgb(0xFF, 0xFF, 0xFF),
            ..LazaroboxTheme::default()
        };
        assert!(t.group_colors().is_empty());
    }

    #[test]
    fn a_color_that_is_not_rgb_leaves_no_group_color_rather_than_a_confusable_one() {
        let t = LazaroboxTheme {
            warning_orange: Color::Yellow,
            ..LazaroboxTheme::default()
        };
        assert!(t.group_colors().is_empty());
    }

    // Spec (#544): `[theme]` colors apply over the default palette.
    #[test]
    fn no_theme_colors_is_the_default_palette() {
        assert_eq!(
            LazaroboxTheme::with_colors(&ThemeColors::default()),
            LazaroboxTheme::default()
        );
    }

    #[test]
    fn each_role_changes_its_own_color_only() {
        type Field = fn(&LazaroboxTheme) -> Color;
        let roles: [(Role, Field); 10] = [
            (Role::Background, |t: &LazaroboxTheme| t.bg_base),
            (Role::Panel, |t: &LazaroboxTheme| t.bg_panel),
            (Role::Primary, |t: &LazaroboxTheme| t.primary_cyan),
            (Role::Info, |t: &LazaroboxTheme| t.info_blue),
            (Role::Ai, |t: &LazaroboxTheme| t.ai_purple),
            (Role::Success, |t: &LazaroboxTheme| t.success_green),
            (Role::Warning, |t: &LazaroboxTheme| t.warning_orange),
            (Role::Error, |t: &LazaroboxTheme| t.error_red),
            (Role::Muted, |t: &LazaroboxTheme| t.text_muted),
            (Role::Neutral, |t: &LazaroboxTheme| t.neutral),
        ];
        assert_eq!(roles.len(), Role::ALL.len());
        let default = LazaroboxTheme::default();
        for (role, field) in roles {
            let mut colors = ThemeColors::default();
            colors.set(role, Rgb(1, 2, 3));
            let t = LazaroboxTheme::with_colors(&colors);
            assert_eq!(field(&t), Color::Rgb(1, 2, 3), "{role:?}");
            let mut back = t.clone();
            *back.slot(role) = field(&default);
            assert_eq!(back, default, "{role:?} changed another color");
        }
    }

    #[test]
    fn a_theme_color_reaches_what_is_drawn_with_it() {
        let mut colors = ThemeColors::default();
        colors.set(Role::Primary, Rgb(1, 2, 3));
        colors.set(Role::Background, Rgb(4, 5, 6));
        let t = LazaroboxTheme::with_colors(&colors);
        let style = t.mode_style(AppMode::Normal);
        assert_eq!(style.bg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(style.fg, Some(Color::Rgb(4, 5, 6)));
        assert_eq!(t.palette()[2].1, "#010203");
    }

    #[test]
    fn input_mode_colors_follow_the_theme() {
        let t = LazaroboxTheme {
            success_green: Color::Rgb(1, 2, 3),
            error_red: Color::Rgb(4, 5, 6),
            ..LazaroboxTheme::default()
        };
        assert_eq!(t.input_accent(InputMode::Terminal), Color::Rgb(1, 2, 3));
        assert_eq!(
            t.input_accent(InputMode::Confirm(Confirm::Quit)),
            Color::Rgb(4, 5, 6)
        );
    }

    #[test]
    fn hex_formats_rgb_as_uppercase_hash_rrggbb() {
        assert_eq!(hex(Color::from_u32(0x00181E24)), "#181E24");
        assert_eq!(hex(Color::Rgb(0, 0, 0)), "#000000");
        assert_eq!(hex(Color::Rgb(1, 171, 255)), "#01ABFF");
    }

    #[test]
    fn hex_falls_back_to_the_color_name_for_non_rgb() {
        assert_eq!(hex(Color::Red), "Red");
    }

    #[test]
    fn palette_lists_eight_entries_with_hex_derived_from_color() {
        let t = LazaroboxTheme::default();
        let palette = t.palette();
        assert_eq!(palette.len(), 8);
        for (name, label, color) in palette {
            assert_eq!(label, hex(color), "{name}");
        }
    }

    #[test]
    fn palette_hex_follows_a_changed_color() {
        let t = LazaroboxTheme {
            bg_base: Color::Rgb(1, 2, 3),
            ..LazaroboxTheme::default()
        };
        assert_eq!(t.palette()[0].1, "#010203");
    }
    #[test]
    fn neutral_is_outside_the_palette_and_the_palette_keeps_its_eight_entries() {
        let t = LazaroboxTheme::default();
        assert_eq!(t.neutral, Color::from_u32(0x00CDD6F4));
        assert_eq!(t.palette().len(), 8);
        assert!(
            t.palette()
                .iter()
                .all(|(name, _, c)| *name != "neutral" && *c != t.neutral)
        );
    }

    #[test]
    fn each_provider_has_its_colour_and_the_local_glyph_is_purple() {
        let t = LazaroboxTheme::default();
        assert_eq!(t.provider_color(Provider::Anthropic), t.warning_orange);
        assert_eq!(t.provider_color(Provider::Google), t.info_blue);
        assert_eq!(t.provider_color(Provider::OpenAi), t.neutral);
        assert_eq!(t.provider_color(Provider::Local), t.ai_purple);
        assert_eq!(t.provider_color(Provider::Other), t.text_muted);
        assert_eq!(Provider::Local.glyph(), '\u{2B21}');
    }
}

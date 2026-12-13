use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph, Widget},
};

use crate::app::{AppMode, InputMode};
use crate::core::ai::chat::memory::MemBadge;
use crate::core::copy::SelectionKind;
use crate::core::update;
use crate::ui::theme::LazaroboxTheme;

pub mod thinking;
use thinking::ThinkingView;

/// Nerd Font powerline glyph "upper left triangle" (U+E0BC).
/// Placed right after a left-hand block: `fg` = that block's bg, `bg` = the
/// next segment's bg. The filled upper-left half continues the block and the
/// edge slants like "/".
const SLANT_RIGHT: &str = "\u{E0BC}";

/// Nerd Font powerline glyph "lower right triangle" (U+E0BA).
/// Placed right before a right-hand block: `fg` = that block's bg, `bg` = the
/// surrounding bg. The filled lower-right half starts the block with a "/" edge.
const SLANT_LEFT: &str = "\u{E0BA}";

/// Powerline-style status line: `[ mode ][ path ]` on the left, `[ right ]`
/// on the right, with a flexible `bg_base` fill in between.
pub struct StatusLine<'a> {
    theme: &'a LazaroboxTheme,
    label: &'a str,
    accent: Color,
    path: &'a str,
    right: &'a str,
    zoomed: bool,
    copy_position: Option<(usize, usize)>,
    marker: Option<SelectionKind>,
    thinking: Option<ThinkingView>,
    memory: Option<MemBadge>,
    usage: Option<&'a str>,
    context: Option<u8>,
    update: Option<&'a str>,
    download: Option<&'a str>,
    local_only: bool,
    /// A project rule alone makes the focused chat local only.
    local_project: bool,
}

impl<'a> StatusLine<'a> {
    pub fn new(theme: &'a LazaroboxTheme, mode: AppMode, path: &'a str, model: &'a str) -> Self {
        Self {
            theme,
            label: mode.label(),
            accent: theme.accent(mode),
            path,
            right: model,
            zoomed: false,
            copy_position: None,
            marker: None,
            thinking: None,
            memory: None,
            usage: None,
            context: None,
            update: None,
            download: None,
            local_only: false,
            local_project: false,
        }
    }

    /// Status line for an input mode (TERMINAL, PREFIX, COPY, quit prompt).
    pub fn input(
        theme: &'a LazaroboxTheme,
        mode: InputMode,
        path: &'a str,
        right: &'a str,
    ) -> Self {
        Self {
            theme,
            label: mode.label(),
            accent: theme.input_accent(mode),
            path,
            right,
            zoomed: false,
            copy_position: None,
            marker: None,
            thinking: None,
            memory: None,
            usage: None,
            context: None,
            update: None,
            download: None,
            local_only: false,
            local_project: false,
        }
    }

    /// Marks the active tab as zoomed (`[Z]` right after the mode label).
    pub fn zoomed(mut self, zoomed: bool) -> Self {
        self.zoomed = zoomed;
        self
    }

    /// COPY viewport position `(rows above the live bottom, history rows)`,
    /// shown as `↑offset/total` right after the mode label.
    pub fn copy_position(mut self, position: Option<(usize, usize)>) -> Self {
        self.copy_position = position;
        self
    }

    /// Selection marker (`VISUAL` or `V-LINE`) after the position indicator.
    pub fn marker(mut self, kind: Option<SelectionKind>) -> Self {
        self.marker = kind;
        self
    }

    /// A label that says more than the mode's own (the quit prompt naming
    /// what still runs), when there is one.
    pub fn label(mut self, label: Option<&'a str>) -> Self {
        if let Some(label) = label {
            self.label = label;
        }
        self
    }

    /// Columns a label can take in a statusline `width` columns wide: the
    /// width less the rest of the mode block.
    pub fn label_room(&self, width: u16) -> usize {
        let rest = self.mode_block_width() - Line::from(self.label).width();
        usize::from(width).saturating_sub(rest)
    }

    /// Over a focused chat pane the TERMINAL label reads `CHAT` (same color);
    /// every other mode keeps its label.
    pub fn chat(mut self, chat: bool) -> Self {
        if chat && self.label == "TERMINAL" {
            self.label = "CHAT";
        }
        self
    }

    /// The memory state shown after the engine (` · mem: ready`), when memory is
    /// active over a focused chat. It is the first thing dropped when the line
    /// is narrow.
    pub fn memory(mut self, memory: Option<MemBadge>) -> Self {
        self.memory = memory;
        self
    }

    /// Today's usage (`today: 1234 tok`), shown after the engine. It is the
    /// first thing dropped when the line is narrow, before the memory state.
    pub fn usage(mut self, usage: Option<&'a str>) -> Self {
        self.usage = usage;
        self
    }

    /// How full the chat's context is, in percent (` · context 42%`), over a
    /// focused chat that has sent a turn. It outranks the memory state and
    /// the update mark when the line is narrow.
    pub fn context(mut self, context: Option<u8>) -> Self {
        self.context = context;
        self
    }

    /// The newer released version, shown as ` · update <ver>` after the
    /// engine. Text only. It outranks the memory state when the line is narrow
    /// and is dropped when even it does not fit.
    pub fn update(mut self, update: Option<&'a str>) -> Self {
        self.update = update;
        self
    }

    /// The mark of a running Hugging Face download (`↓ 42%`), after the
    /// other marks. It outranks them when the line is narrow and is dropped
    /// when even it does not fit.
    pub fn download(mut self, download: Option<&'a str>) -> Self {
        self.download = download;
        self
    }

    /// Local-only mode is on: the right segment starts with `local only · `.
    /// Marks go first when the line is narrow, then the engine text, and the
    /// prefix last, whole.
    pub fn local_only(mut self, on: bool) -> Self {
        self.local_only = on;
        self
    }

    /// A project entry, not the global switch, makes the focused chat local
    /// only: the prefix reads `local only (project) · `. The global text wins
    /// when both apply.
    pub fn project_local_only(mut self, on: bool) -> Self {
        self.local_project = on;
        self
    }

    /// The prefix words of the active rule, if any.
    fn local_words(&self) -> Option<&'static str> {
        match (self.local_only, self.local_project) {
            (true, _) => Some(" local only "),
            (false, true) => Some(" local only (project) "),
            (false, false) => None,
        }
    }

    /// The thinking indicator of the stream being shown, if any.
    pub fn thinking(mut self, view: Option<ThinkingView>) -> Self {
        self.thinking = view;
        self
    }

    /// Columns left for the path text in a statusline `width` columns wide:
    /// what the mode block, the right segment (when it fits) and the path
    /// padding and slant leave over.
    pub fn path_budget(&self, width: u16) -> u16 {
        // Padding on both sides of the path plus the slant that closes it.
        const PATH_DECORATION: usize = 3;
        let left = self.mode_block_width() + PATH_DECORATION;
        let (_, right) = self.fit_right(width);
        let indicator = Line::from(self.indicator(width, right)).width();
        u16::try_from(usize::from(width).saturating_sub(left + right + indicator))
            .unwrap_or(u16::MAX)
    }

    /// The right segment for a statusline `width` columns wide and the columns
    /// it takes (0 when it does not fit next to the mode block, which has
    /// priority). The marks are part of it only if they fit and showing them
    /// costs the thinking indicator nothing; the memory state goes first, then
    /// the update mark, then the context fill, then the download mark. The usage
    /// text goes before all of them.
    fn fit_right(&self, width: u16) -> (Line<'a>, usize) {
        let fits = |line: &Line| line.width() + self.mode_block_width() <= usize::from(width);
        let mut plain = self.right_line(Marks::default());
        let mut plain_width = if fits(&plain) { plain.width() } else { 0 };
        // Local only keeps its prefix, alone, after the engine text is gone.
        if plain_width == 0 && self.local_words().is_some() {
            let alone = self.prefix_line();
            if fits(&alone) {
                plain_width = alone.width();
                plain = alone;
            }
        }
        let indicator = |right: usize| Line::from(self.indicator(width, right)).width();
        // Every set of the marks there are, the most kept first: the download
        // mark weighs most, then the context fill, the update mark and, least,
        // the memory state.
        let wanted = (1..32u8).rev().map(|set| Marks {
            download: set & 16 != 0 && self.download.is_some(),
            context: set & 8 != 0 && self.context.is_some(),
            update: set & 4 != 0 && self.update.is_some(),
            memory: set & 2 != 0 && self.memory.is_some(),
            usage: set & 1 != 0 && self.usage.is_some(),
        });
        for marks in wanted {
            if marks == Marks::default() {
                continue;
            }
            let line = self.right_line(marks);
            if fits(&line) && indicator(line.width()) == indicator(plain_width) {
                let columns = line.width();
                return (line, columns);
            }
        }
        (plain, plain_width)
    }

    /// The thinking indicator fitted to `width`, given the columns the right
    /// segment takes. It gets at most half of what the mode block and the
    /// right segment leave, so the path keeps the other half.
    fn indicator(&self, width: u16, right: usize) -> Vec<Span<'static>> {
        let Some(view) = &self.thinking else {
            return Vec::new();
        };
        let free = usize::from(width).saturating_sub(self.mode_block_width() + right);
        view.spans(self.theme, free / 2)
    }

    fn mode_block_text(&self) -> String {
        let zoom = if self.zoomed { " [Z]" } else { "" };
        let position = self
            .copy_position
            .map(|(offset, total)| format!(" \u{2191}{offset}/{total}"))
            .unwrap_or_default();
        let marker = match self.marker {
            Some(SelectionKind::Char) => " VISUAL",
            Some(SelectionKind::Line) => " V-LINE",
            None => "",
        };
        format!(" \u{25D0} {}{position}{marker}{zoom} ", self.label)
    }

    /// Columns taken by the mode block and the slant that closes it.
    fn mode_block_width(&self) -> usize {
        Line::from(self.mode_block_text()).width() + 1
    }

    fn left_line(&self) -> Line<'a> {
        let t = self.theme;
        let mode_style = Style::new().bg(self.accent).fg(t.bg_base);
        Line::from(vec![
            Span::styled(
                self.mode_block_text(),
                mode_style.add_modifier(Modifier::BOLD),
            ),
            Span::styled(SLANT_RIGHT, Style::new().fg(self.accent).bg(t.bg_panel)),
            Span::styled(
                format!(" {} ", self.path),
                Style::new().fg(t.text_muted).bg(t.bg_panel),
            ),
            Span::styled(SLANT_RIGHT, Style::new().fg(t.bg_panel).bg(t.bg_base)),
        ])
    }

    /// The prefix of local-only mode, alone, when the line has no room for
    /// the engine text next to it.
    fn prefix_line(&self) -> Line<'a> {
        let t = self.theme;
        Line::from(vec![
            Span::styled(SLANT_LEFT, Style::new().fg(t.bg_panel).bg(t.bg_base)),
            Span::styled(
                self.local_words().unwrap_or_default(),
                Style::new().fg(t.warning_orange).bg(t.bg_panel),
            ),
        ])
    }

    /// The right segment: the engine (or shell) text, then the `marks` asked
    /// for: the update mark, the memory state and the download mark.
    fn right_line(&self, marks: Marks) -> Line<'a> {
        let t = self.theme;
        let mut spans = vec![Span::styled(
            SLANT_LEFT,
            Style::new().fg(t.bg_panel).bg(t.bg_base),
        )];
        if let Some(words) = self.local_words() {
            spans.push(Span::styled(
                format!("{words}\u{b7}"),
                Style::new().fg(t.warning_orange).bg(t.bg_panel),
            ));
        }
        spans.push(Span::styled(
            format!(" {}", self.right),
            Style::new().fg(t.primary_cyan).bg(t.bg_panel),
        ));
        if let Some(text) = self.usage.filter(|_| marks.usage) {
            spans.push(Span::styled(
                format!(" \u{b7} {text}"),
                Style::new().fg(t.text_muted).bg(t.bg_panel),
            ));
        }
        if let Some(version) = self.update.filter(|_| marks.update) {
            spans.push(Span::styled(
                format!(" \u{b7} {}", update::status_mark(version)),
                Style::new().fg(t.warning_orange).bg(t.bg_panel),
            ));
        }
        if let Some(percent) = self.context.filter(|_| marks.context) {
            let color = if percent >= 90 {
                t.warning_orange
            } else {
                t.text_muted
            };
            spans.push(Span::styled(
                format!(" \u{b7} context {percent}%"),
                Style::new().fg(color).bg(t.bg_panel),
            ));
        }
        if let Some(badge) = self.memory.filter(|_| marks.memory) {
            let (text, color) = match badge {
                MemBadge::Ready => ("ready", t.text_muted),
                MemBadge::Checking => ("checking", t.text_muted),
                MemBadge::Unavailable => ("unavailable", t.warning_orange),
            };
            spans.push(Span::styled(
                format!(" \u{b7} mem: {text}"),
                Style::new().fg(color).bg(t.bg_panel),
            ));
        }
        if let Some(download) = self.download.filter(|_| marks.download) {
            spans.push(Span::styled(
                format!(" \u{b7} {download}"),
                Style::new().fg(t.primary_cyan).bg(t.bg_panel),
            ));
        }
        spans.push(Span::styled(
            " ",
            Style::new().fg(t.primary_cyan).bg(t.bg_panel),
        ));
        Line::from(spans)
    }
}

/// Which marks a right segment shows.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Marks {
    usage: bool,
    memory: bool,
    context: bool,
    update: bool,
    download: bool,
}

impl Widget for StatusLine<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Block::new()
            .style(Style::new().bg(self.theme.bg_base))
            .render(area, buf);

        // The mode block has priority: the right segment is dropped when it
        // would not fit next to it.
        let (right, columns) = self.fit_right(area.width);
        let right_width = u16::try_from(columns).unwrap_or(u16::MAX);
        let indicator = Line::from(self.indicator(area.width, usize::from(right_width)));
        let indicator_width = u16::try_from(indicator.width()).unwrap_or(u16::MAX);
        let [left_area, indicator_area, right_area] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(indicator_width),
            Constraint::Length(right_width),
        ])
        .areas(area);

        Paragraph::new(self.left_line()).render(left_area, buf);
        Paragraph::new(indicator).render(indicator_area, buf);
        Paragraph::new(right).render(right_area, buf);
    }
}

#[cfg(test)]
mod chat_tests;
#[cfg(test)]
mod context_tests;
#[cfg(test)]
mod download_tests;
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
    use ratatui::{Terminal, backend::TestBackend};

    const WIDTH: u16 = 60;
    const PATH: &str = "~/lazarobox-shell";
    const MODEL: &str = "ollama \u{b7} llama3.2";

    fn render_with(theme: &LazaroboxTheme, mode: AppMode) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, 1)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(StatusLine::new(theme, mode, PATH, MODEL), frame.area())
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn render(mode: AppMode) -> Buffer {
        render_with(&LazaroboxTheme::default(), mode)
    }

    fn line_text(buf: &Buffer) -> String {
        (0..WIDTH).map(|x| buf[(x, 0)].symbol()).collect()
    }

    #[test]
    fn mode_block_follows_mode_accent_and_is_bold() {
        let t = LazaroboxTheme::default();
        let cases = [
            (AppMode::Normal, t.primary_cyan),
            (AppMode::AiChat, t.ai_purple),
            (AppMode::Metrics, t.success_green),
            (AppMode::Settings, t.warning_orange),
        ];
        for (mode, accent) in cases {
            let buf = render(mode);
            let cell = &buf[(1, 0)];
            assert_eq!(cell.bg, accent, "bg for {mode:?}");
            assert_eq!(cell.fg, t.bg_base, "fg for {mode:?}");
            assert!(cell.modifier.contains(Modifier::BOLD), "bold for {mode:?}");
        }
    }

    #[test]
    fn mode_label_is_rendered() {
        assert!(line_text(&render(AppMode::Normal)).contains("NORMAL"));
        assert!(line_text(&render(AppMode::AiChat)).contains("AI CHAT"));
    }

    #[test]
    fn path_segment_uses_panel_bg_and_muted_fg() {
        let t = LazaroboxTheme::default();
        let text = line_text(&render(AppMode::Normal));
        let idx = text.chars().position(|c| c == '~').unwrap() as u16;
        let buf = render(AppMode::Normal);
        assert_eq!(buf[(idx, 0)].bg, t.bg_panel);
        assert_eq!(buf[(idx, 0)].fg, t.text_muted);
    }

    #[test]
    fn model_text_ends_at_right_edge() {
        let buf = render(AppMode::Normal);
        let text = line_text(&buf);
        assert!(text.ends_with(&format!("{MODEL} ")));
        let last = &buf[(WIDTH - 1, 0)];
        assert_eq!(last.bg, LazaroboxTheme::default().bg_panel);
        assert_eq!(last.fg, LazaroboxTheme::default().primary_cyan);
    }

    #[test]
    fn middle_fill_uses_bg_base() {
        let t = LazaroboxTheme::default();
        let buf = render(AppMode::Normal);
        // Cells strictly between the left cluster and the right cluster.
        let left_w = Line::from(" \u{25D0} NORMAL ").width() + 1 + (PATH.chars().count() + 2) + 1;
        let right_w = 1 + MODEL.chars().count() + 2;
        for x in left_w..(WIDTH as usize - right_w) {
            assert_eq!(buf[(x as u16, 0)].bg, t.bg_base, "x={x}");
        }
    }

    #[test]
    fn colors_come_from_the_theme() {
        let theme = LazaroboxTheme {
            primary_cyan: Color::Rgb(1, 2, 3),
            bg_base: Color::Rgb(4, 5, 6),
            bg_panel: Color::Rgb(7, 8, 9),
            text_muted: Color::Rgb(10, 11, 12),
            ..LazaroboxTheme::default()
        };
        let buf = render_with(&theme, AppMode::Normal);
        assert_eq!(buf[(1, 0)].bg, Color::Rgb(1, 2, 3));
        assert_eq!(buf[(1, 0)].fg, Color::Rgb(4, 5, 6));
        assert_eq!(buf[(WIDTH - 1, 0)].fg, Color::Rgb(1, 2, 3));
        assert_eq!(buf[(WIDTH - 1, 0)].bg, Color::Rgb(7, 8, 9));
        assert_eq!(buf[(WIDTH / 2, 0)].bg, Color::Rgb(4, 5, 6));
    }

    #[test]
    fn snapshot_normal_mode() {
        insta::assert_snapshot!(line_text(&render(AppMode::Normal)));
    }

    const SHELL: &str = "zsh";

    fn input_modes() -> [InputMode; 8] {
        [
            InputMode::Terminal,
            InputMode::Prefix,
            InputMode::Copy(CopyState::default()),
            InputMode::Confirm(Confirm::Quit),
            group('w'),
            group('g'),
            InputMode::Resize,
            group('b'),
        ]
    }

    fn render_input_at(mode: InputMode, width: u16) -> Buffer {
        let theme = LazaroboxTheme::default();
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(StatusLine::input(&theme, mode, PATH, SHELL), frame.area())
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn text_of(buf: &Buffer) -> String {
        (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect()
    }

    #[test]
    fn input_label_is_rendered_per_mode() {
        let expected = [
            (InputMode::Terminal, "TERMINAL"),
            (InputMode::Prefix, "PREFIX"),
            (InputMode::Copy(CopyState::default()), "COPY"),
            (InputMode::Confirm(Confirm::Quit), "Quit? (y/n)"),
            (group('w'), "WINDOW"),
            (group('t'), "TAB"),
            (group('g'), "GO"),
            (group('b'), "BUFFER"),
            (InputMode::Resize, "RESIZE"),
            (InputMode::Menu, "MENU"),
        ];
        for (mode, label) in expected {
            let text = text_of(&render_input_at(mode, WIDTH));
            assert!(text.contains(label), "{label:?} in {text:?}");
        }
    }

    #[test]
    fn input_block_uses_the_input_mode_color_and_bold() {
        let t = LazaroboxTheme::default();
        for mode in input_modes() {
            let buf = render_input_at(mode, WIDTH);
            let cell = &buf[(1, 0)];
            assert_eq!(cell.bg, t.input_accent(mode), "bg for {mode:?}");
            assert_eq!(cell.fg, t.bg_base, "fg for {mode:?}");
            assert!(cell.modifier.contains(Modifier::BOLD), "bold for {mode:?}");
        }
    }

    #[test]
    fn input_block_slant_continues_the_mode_color() {
        let t = LazaroboxTheme::default();
        for mode in input_modes() {
            let buf = render_input_at(mode, WIDTH);
            let slant_x = (0..WIDTH)
                .find(|&x| buf[(x, 0)].symbol() == SLANT_RIGHT)
                .unwrap();
            assert_eq!(buf[(slant_x, 0)].fg, t.input_accent(mode), "{mode:?}");
        }
    }

    #[test]
    fn input_shows_path_and_right_segment() {
        let buf = render_input_at(InputMode::Terminal, WIDTH);
        let text = text_of(&buf);
        assert!(text.contains(PATH));
        assert!(text.ends_with(&format!("{SHELL} ")));
    }

    #[test]
    fn narrow_width_keeps_the_mode_block_and_drops_the_right_segment() {
        // " ◐ TERMINAL " (12) + slant (1) leaves no room for path or shell.
        let buf = render_input_at(InputMode::Terminal, 14);
        let text = text_of(&buf);
        assert!(text.contains("TERMINAL"), "{text:?}");
        assert!(!text.contains(SHELL), "{text:?}");
    }

    #[test]
    fn degenerate_widths_do_not_panic() {
        for width in [0, 1, 2, 5] {
            for mode in input_modes() {
                render_input_at(mode, width);
            }
        }
    }

    #[test]
    fn snapshot_input_terminal() {
        insta::assert_snapshot!(text_of(&render_input_at(InputMode::Terminal, WIDTH)));
    }

    #[test]
    fn snapshot_input_prefix() {
        insta::assert_snapshot!(text_of(&render_input_at(InputMode::Prefix, WIDTH)));
    }

    #[test]
    fn snapshot_input_copy() {
        let mode = InputMode::Copy(CopyState::default());
        insta::assert_snapshot!(text_of(&render_input_at(mode, WIDTH)));
    }

    #[test]
    fn snapshot_input_confirm_quit() {
        insta::assert_snapshot!(text_of(&render_input_at(
            InputMode::Confirm(Confirm::Quit),
            WIDTH
        )));
    }

    #[test]
    fn snapshot_input_group_window() {
        insta::assert_snapshot!(text_of(&render_input_at(group('w'), WIDTH)));
    }

    #[test]
    fn snapshot_input_group_tab() {
        insta::assert_snapshot!(text_of(&render_input_at(group('t'), WIDTH)));
    }

    #[test]
    fn snapshot_input_group_go() {
        insta::assert_snapshot!(text_of(&render_input_at(group('g'), WIDTH)));
    }

    #[test]
    fn snapshot_input_group_buffer() {
        insta::assert_snapshot!(text_of(&render_input_at(group('b'), WIDTH)));
    }

    #[test]
    fn snapshot_input_resize() {
        insta::assert_snapshot!(text_of(&render_input_at(InputMode::Resize, WIDTH)));
    }

    #[test]
    fn snapshot_input_menu() {
        insta::assert_snapshot!(text_of(&render_input_at(InputMode::Menu, WIDTH)));
    }

    #[test]
    fn snapshot_input_narrow() {
        insta::assert_snapshot!(text_of(&render_input_at(InputMode::Terminal, 14)));
    }

    fn render_zoomed(mode: InputMode, zoomed: bool) -> Buffer {
        let theme = LazaroboxTheme::default();
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, 1)).unwrap();
        terminal
            .draw(|frame| {
                let line = StatusLine::input(&theme, mode, PATH, SHELL).zoomed(zoomed);
                frame.render_widget(line, frame.area())
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    // Spec: Zoomed; the indicator sits in the mode block, before the path.
    #[test]
    fn the_zoom_indicator_follows_the_mode_label() {
        let t = LazaroboxTheme::default();
        for mode in input_modes() {
            let buf = render_zoomed(mode, true);
            let text = text_of(&buf);
            let label = text.find(mode.label()).unwrap();
            let zoom = text
                .find("[Z]")
                .unwrap_or_else(|| panic!("no [Z] in {text:?}"));
            assert!(label < zoom && zoom < text.find(PATH).unwrap(), "{text:?}");
            let x = text[..zoom].chars().count() as u16;
            assert_eq!(buf[(x, 0)].bg, t.input_accent(mode), "{mode:?}");
        }
    }

    // Spec: Unzoomed.
    #[test]
    fn the_zoom_indicator_is_absent_when_not_zoomed() {
        for mode in input_modes() {
            let text = text_of(&render_zoomed(mode, false));
            assert!(!text.contains("[Z]"), "{text:?}");
        }
    }

    #[test]
    fn the_path_budget_accounts_for_the_zoom_indicator() {
        let theme = LazaroboxTheme::default();
        let plain = StatusLine::input(&theme, InputMode::Terminal, "", SHELL);
        let zoomed = StatusLine::input(&theme, InputMode::Terminal, "", SHELL).zoomed(true);
        assert_eq!(zoomed.path_budget(WIDTH) + 4, plain.path_budget(WIDTH));
    }

    fn render_copy(position: Option<(usize, usize)>, width: u16) -> Buffer {
        let theme = LazaroboxTheme::default();
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
        terminal
            .draw(|frame| {
                let mode = InputMode::Copy(CopyState::default());
                let line = StatusLine::input(&theme, mode, PATH, SHELL).copy_position(position);
                frame.render_widget(line, frame.area())
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    // Spec: Position indicator; sits in the mode block, before the path.
    #[test]
    fn the_copy_position_follows_the_mode_label_in_the_mode_block() {
        let t = LazaroboxTheme::default();
        let buf = render_copy(Some((12, 340)), WIDTH);
        let text = text_of(&buf);
        let at = text
            .find("COPY \u{2191}12/340")
            .unwrap_or_else(|| panic!("{text:?}"));
        assert!(at < text.find(PATH).unwrap(), "{text:?}");
        let x = text[..at].chars().count() as u16 + 8;
        assert_eq!(
            buf[(x, 0)].bg,
            t.input_accent(InputMode::Copy(CopyState::default()))
        );
        insta::assert_snapshot!(text);
    }

    // Spec: Bottom of the history shows an explicit zero.
    #[test]
    fn the_copy_position_shows_an_explicit_zero_offset() {
        let text = text_of(&render_copy(Some((0, 340)), WIDTH));
        assert!(text.contains("COPY \u{2191}0/340"), "{text:?}");
    }

    // Spec: No history shows the bare label.
    #[test]
    fn no_copy_position_leaves_the_bare_label() {
        let text = text_of(&render_copy(None, WIDTH));
        assert!(text.contains("COPY "), "{text:?}");
        assert!(!text.contains('\u{2191}'), "{text:?}");
    }

    #[test]
    fn the_path_budget_accounts_for_the_copy_position() {
        let theme = LazaroboxTheme::default();
        let mode = InputMode::Copy(CopyState::default());
        let plain = StatusLine::input(&theme, mode, "", SHELL);
        let placed = StatusLine::input(&theme, mode, "", SHELL).copy_position(Some((12, 340)));
        // " \u{2191}12/340" is 8 columns wide.
        assert_eq!(placed.path_budget(WIDTH) + 8, plain.path_budget(WIDTH));
    }

    // Spec: Narrow width never panics.
    #[test]
    fn a_narrow_copy_statusline_never_panics() {
        for width in 0..40 {
            for position in [
                None,
                Some((0, 0)),
                Some((12, 340)),
                Some((usize::MAX, usize::MAX)),
            ] {
                render_copy(position, width);
            }
        }
    }

    fn render_marker(
        position: Option<(usize, usize)>,
        kind: Option<SelectionKind>,
        zoomed: bool,
        width: u16,
    ) -> Buffer {
        let theme = LazaroboxTheme::default();
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
        terminal
            .draw(|frame| {
                let mode = InputMode::Copy(CopyState::default());
                let line = StatusLine::input(&theme, mode, PATH, SHELL)
                    .copy_position(position)
                    .marker(kind)
                    .zoomed(zoomed);
                frame.render_widget(line, frame.area())
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    // statusline: Marker with indicator.
    #[test]
    fn the_marker_follows_the_position_indicator() {
        let text = text_of(&render_marker(
            Some((12, 340)),
            Some(SelectionKind::Char),
            false,
            WIDTH,
        ));
        assert!(text.contains("COPY \u{2191}12/340 VISUAL "), "{text:?}");
        insta::assert_snapshot!(text);
    }

    // statusline: Line marker without history.
    #[test]
    fn the_line_marker_follows_the_label_without_history() {
        let text = text_of(&render_marker(
            None,
            Some(SelectionKind::Line),
            false,
            WIDTH,
        ));
        assert!(text.contains("COPY V-LINE "), "{text:?}");
    }

    // statusline: Marker gone.
    #[test]
    fn no_marker_leaves_the_indicator_alone() {
        let text = text_of(&render_marker(Some((12, 340)), None, false, WIDTH));
        assert!(text.contains("COPY \u{2191}12/340 "), "{text:?}");
        assert!(
            !text.contains("VISUAL") && !text.contains("V-LINE"),
            "{text:?}"
        );
    }

    #[test]
    fn the_marker_sits_before_the_zoom_indicator() {
        let text = text_of(&render_marker(
            Some((12, 340)),
            Some(SelectionKind::Char),
            true,
            WIDTH,
        ));
        assert!(text.contains("COPY \u{2191}12/340 VISUAL [Z] "), "{text:?}");
    }

    #[test]
    fn the_label_stays_copy_with_a_selection() {
        assert_eq!(InputMode::Copy(CopyState::default()).label(), "COPY");
    }

    #[test]
    fn the_path_budget_accounts_for_the_marker() {
        let theme = LazaroboxTheme::default();
        let mode = InputMode::Copy(CopyState::default());
        let plain = StatusLine::input(&theme, mode, "", SHELL);
        let marked = StatusLine::input(&theme, mode, "", SHELL).marker(Some(SelectionKind::Char));
        // " VISUAL" and " V-LINE" are 7 columns wide.
        assert_eq!(marked.path_budget(WIDTH) + 7, plain.path_budget(WIDTH));
    }

    // statusline: Narrow width.
    #[test]
    fn a_narrow_statusline_with_a_marker_never_panics() {
        for width in 0..=40 {
            for kind in [None, Some(SelectionKind::Char), Some(SelectionKind::Line)] {
                render_marker(Some((12, 340)), kind, true, width);
            }
        }
    }
}
#[cfg(test)]
mod local_only_tests;
#[cfg(test)]
mod update_tests;
#[cfg(test)]
mod usage_tests;

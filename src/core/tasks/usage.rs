//! Whose each agent of the board is and what it used, as its engine said.
//! Pure: the app brings the figures, the widget the colours.

use super::tiles::Tile;
use crate::core::ai::{
    agents::AgentKey,
    chat::{
        provider::{Provider, classify},
        usage::model_id,
        usage_fmt::tok,
        usage_view::{Billing, Spent, dollar_part},
        wrap::text_width,
    },
    cloud::forwards_off_machine,
    sanitize,
};
use crate::core::width::cut_graphemes;

/// Whose an agent is, on what model, and what it used since it opened.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Usage {
    /// `None` for a chat that has not talked to an engine yet.
    pub provider: Option<Provider>,
    pub model: String,
    pub spent: Spent,
}

/// The fewest columns a cut model is shown in.
const MODEL_MIN: usize = 6;

/// What the owner of an agent is called on the board.
fn name(provider: Provider) -> &'static str {
    match provider {
        Provider::Anthropic => "Claude",
        other => other.label(),
    }
}

/// What `/cost` puts before a figure that lacks some of it.
fn floor(lacks: bool) -> &'static str {
    ["", "~"][usize::from(lacks)]
}

/// The figure as `/cost` writes it: never 0 for one nobody gave.
fn tokens(spent: Spent) -> String {
    let known = |n| format!("{}{}", floor(spent.partial), tok(n));
    spent.tokens.map_or_else(|| "no data".to_owned(), known)
}

impl Usage {
    /// Nothing used yet. A model that a local daemon sends to a cloud is not
    /// local, and who serves it is not who made it.
    pub fn of(engine: &str, model: &str) -> Usage {
        let line = |raw| sanitize::clean(raw).replace(|c: char| c.is_control(), " ");
        let (engine, model) = (line(engine), line(model));
        let provider = match forwards_off_machine(&engine, Some(&model)) {
            true => Provider::Other,
            false => classify(&engine, Some(&model)),
        };
        Usage {
            provider: (!engine.is_empty()).then_some(provider),
            model: model_id(&model).unwrap_or_default(),
            spent: Spent::default(),
        }
    }

    /// `⬡ Local` and ` · qwen3:14b · 12.4k tok` in at most `width` columns.
    /// The model goes first, then the name and then the tokens.
    pub fn row(&self, width: usize) -> (String, String) {
        let tokens = tokens(self.spent);
        let Some(provider) = self.provider else {
            let fits = text_width(&tokens) <= width;
            return (String::new(), if fits { tokens } else { String::new() });
        };
        let glyph = provider.glyph().to_string();
        let whole = format!("{glyph} {}", name(provider));
        let room = width.saturating_sub(text_width(&format!("{whole} ·  · {tokens}")));
        let model = match room >= MODEL_MIN.min(text_width(&self.model)) {
            true => cut_graphemes(&self.model, room),
            false => String::new(),
        };
        let mut rows = vec![
            (whole, format!(" · {tokens}")),
            (glyph.clone(), format!(" {tokens}")),
            (glyph, String::new()),
        ];
        if !model.is_empty() {
            rows.insert(0, (rows[0].0.clone(), format!(" · {model} · {tokens}")));
        }
        let fits = |(who, rest): &(String, String)| text_width(who) + text_width(rest) <= width;
        rows.into_iter().find(fits).unwrap_or_default()
    }
}

/// The agents of the board together.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Fleet {
    /// How many agents each provider has, in the order of [`Provider::ALL`].
    pub providers: Vec<(Provider, usize)>,
    /// What they used since each one opened.
    pub spent: Spent,
    /// The ones with no figure, which the total leaves out.
    pub silent: usize,
}

/// A piece of the header, with the provider that gives its colour.
pub type Piece = (String, Option<Provider>);

impl Fleet {
    pub fn of(tiles: &[Tile]) -> Fleet {
        let count = |p| (tiles.iter().filter(|t| t.usage.provider == Some(p))).count();
        let providers = Provider::ALL.map(|p| (p, count(p)));
        // A chat has the figures of its workers.
        let chats = tiles.iter().filter(|t| matches!(t.key, AgentKey::Chat(_)));
        let spent = chats.map(|t| t.usage.spent);
        Fleet {
            providers: providers.into_iter().filter(|(_, n)| *n > 0).collect(),
            spent: spent.clone().fold(Spent::default(), Spent::plus),
            silent: spent.filter(|s| s.tokens.is_none()).count(),
        }
    }

    /// ` · ✻ Claude 2 · ⬡ Local 3 · these agents: 48.2k tok · 1 no data` and
    /// the dollars, in at most `width` columns. From the right each piece
    /// goes, then the names.
    pub fn row(&self, billing: Option<Billing>, width: usize) -> Vec<Piece> {
        let owners = |named: bool| {
            let pieces = self.providers.iter().map(|(p, n)| {
                let name = [String::new(), format!(" {}", name(*p))];
                let text = format!(" · {}{} {n}", p.glyph(), name[usize::from(named)]);
                (text, Some(*p))
            });
            pieces.collect::<Vec<Piece>>()
        };
        let mut whole = owners(true);
        let least = whole.len();
        if least > 0 || self.spent.tokens.is_some() {
            whole.push((format!(" · these agents: {}", tokens(self.spent)), None));
        }
        if self.silent > 0 && self.spent.tokens.is_some() {
            whole.push((format!(" · {} no data", self.silent), None));
        }
        if let (Some(micros), Some(mode)) = (self.spent.cost_micros, billing) {
            let usd = dollar_part(micros, mode);
            whole.push((
                format!(" · Claude {}{usd}", floor(self.spent.unpriced)),
                None,
            ));
        }
        let cuts = (least..=whole.len()).rev().map(|n| whole[..n].to_vec());
        let fits = |row: &Vec<Piece>| row.iter().map(|p| text_width(&p.0)).sum::<usize>() <= width;
        let mut rows = cuts.chain([owners(false)]);
        rows.find(fits).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        ai::orchestra::{RunId, WorkerId, WorkerKey},
        layout::PaneId,
    };

    fn used(engine: &str, model: &str, tokens: Option<u64>) -> Usage {
        let mut usage = Usage::of(engine, model);
        usage.spent.tokens = tokens;
        usage
    }

    fn line(usage: &Usage, width: usize) -> String {
        let (who, rest) = usage.row(width);
        format!("{who}{rest}")
    }

    #[test]
    fn a_row_drops_the_model_then_the_name_then_the_tokens() {
        let usage = used("ollama", "qwen3:14b", Some(12_400));
        for (width, want) in [
            (80, "⬡ Local · qwen3:14b · 12.4k tok"),
            (31, "⬡ Local · qwen3:14b · 12.4k tok"),
            (28, "⬡ Local · qwen3… · 12.4k tok"),
            (27, "⬡ Local · 12.4k tok"),
            (19, "⬡ Local · 12.4k tok"),
            (18, "⬡ 12.4k tok"),
            (11, "⬡ 12.4k tok"),
            (10, "⬡"),
            (1, "⬡"),
            (0, ""),
        ] {
            assert_eq!(line(&usage, width), want, "{width}");
        }
    }

    #[test]
    fn no_figure_is_no_data_and_zero_is_a_figure() {
        let row = |tokens| line(&used("codex", "gpt-5", tokens), 60);
        assert_eq!(row(None), "❂ OpenAI · gpt-5 · no data");
        assert_eq!(row(Some(0)), "❂ OpenAI · gpt-5 · 0 tok");
        assert_eq!(line(&used("claude", "", None), 60), "✻ Claude · no data");
        // A chat that has not started has no engine to name.
        assert_eq!(line(&Usage::of("", ""), 60), "no data");
        assert_eq!(line(&Usage::of("", ""), 3), "");
    }

    #[test]
    fn a_model_served_by_a_cloud_is_not_local() {
        let whose = |engine, model| Usage::of(engine, model).provider;
        assert_eq!(whose("ollama", "llama3:8b"), Some(Provider::Local));
        assert_eq!(whose("llamacpp", ""), Some(Provider::Local));
        for model in ["gpt-oss:120b-cloud", "kimi-k2:cloud", ""] {
            assert_eq!(whose("ollama", model), Some(Provider::Other), "{model}");
        }
        assert_eq!(whose("claude", "opus"), Some(Provider::Anthropic));
    }

    #[test]
    fn a_figure_that_lacks_something_has_the_mark_of_cost() {
        let mut usage = used("ollama", "qwen3:14b", Some(12_400));
        usage.spent.partial = true;
        assert_eq!(line(&usage, 32), "⬡ Local · qwen3:14b · ~12.4k tok");
        assert_eq!(line(&usage, 12), "⬡ ~12.4k tok");
        assert_eq!(line(&usage, 11), "⬡");
        usage.spent.tokens = None;
        assert_eq!(line(&usage, 32), "⬡ Local · qwen3:14b · no data");
        usage = used("claude", "opus", Some(500));
        usage.spent.cost_micros = Some(5_000);
        usage.spent.unpriced = true;
        assert_eq!(line(&usage, 32), "✻ Claude · opus · 500 tok");
        let whole = tile(
            AgentKey::Chat(PaneId::for_test(2)),
            used("ollama", "", Some(1)),
        );
        let total = |usage: &Usage| {
            let tiles = [
                tile(AgentKey::Chat(PaneId::for_test(1)), usage.clone()),
                whole.clone(),
            ];
            let row = Fleet::of(&tiles).row(Some(Billing::PerToken), 200);
            row.into_iter().map(|p| p.0).collect::<String>()
        };
        let want = "these agents: 501 tok · Claude ~$0.0050";
        assert!(total(&usage).ends_with(want), "{}", total(&usage));
        usage.spent = Spent {
            partial: true,
            unpriced: false,
            ..usage.spent
        };
        let want = "these agents: ~501 tok · Claude $0.0050";
        assert!(total(&usage).ends_with(want), "{}", total(&usage));
    }

    #[test]
    fn a_model_file_is_named_without_its_path() {
        for path in ["/home/me/models/Qwen3-14B-Q4.gguf", "Qwen3-14B-Q4.gguf"] {
            let usage = Usage::of("llamacpp", path);
            assert_eq!(usage.model, "Qwen3-14B-Q4");
            assert_eq!(usage.provider, Some(Provider::Local));
        }
        assert_eq!(Usage::of("ollama", "hf.co/a/b:Q4").model, "hf.co/a/b:Q4");
    }

    #[test]
    fn the_names_are_one_clean_line() {
        let usage = Usage::of("ollama\u{1b}[2J", "a\u{7}b\nc");
        assert_eq!(usage.provider, Some(Provider::Local));
        assert!(!usage.model.chars().any(char::is_control), "{usage:?}");
    }

    fn tile(key: AgentKey, usage: Usage) -> Tile {
        Tile {
            key,
            chip: crate::core::tasks::tiles::Chip::Running,
            name: Default::default(),
            place: String::new(),
            usage,
            tools: None,
            using: None,
            status: String::new(),
            task: None,
            term: None,
            hand: false,
            ask: None,
            loadout: None,
            unseen: false,
            lit: false,
        }
    }

    fn fleet() -> Fleet {
        let pane = PaneId::for_test;
        let worker = WorkerKey {
            run: RunId(1),
            worker: WorkerId(1),
        };
        let mut claude = used("claude", "opus", Some(40_000));
        claude.spent.cost_micros = Some(120_000);
        Fleet::of(&[
            tile(
                AgentKey::Chat(pane(1)),
                used("ollama", "q:1b", Some(10_000)),
            ),
            tile(AgentKey::Chat(pane(2)), claude),
            // Its chat counts it already.
            tile(
                AgentKey::Worker(pane(2), worker),
                used("codex", "gpt-5", Some(7_000)),
            ),
            tile(AgentKey::Chat(pane(3)), used("claude", "terminal", None)),
            tile(AgentKey::Chat(pane(4)), Usage::default()),
        ])
    }

    #[test]
    fn the_total_counts_each_figure_once_and_says_who_gave_none() {
        let fleet = fleet();
        let (a, o, l) = (Provider::Anthropic, Provider::OpenAi, Provider::Local);
        assert_eq!(fleet.providers, [(a, 2), (o, 1), (l, 1)]);
        assert_eq!(
            fleet.spent.tokens,
            Some(50_000),
            "the worker is in its chat"
        );
        assert_eq!(fleet.silent, 2);
    }

    #[test]
    fn the_header_drops_the_dollars_then_the_total_then_the_names() {
        let fleet = fleet();
        let row = |width| {
            let pieces = fleet.row(Some(Billing::Subscription), width);
            pieces.into_iter().map(|p| p.0).collect::<String>()
        };
        let names = " · ✻ Claude 2 · ❂ OpenAI 1 · ⬡ Local 1";
        let total = " · these agents: 50.0k tok";
        let silent = " · 2 no data";
        let usd = " · Claude $0.1200 list-price equivalent";
        for (width, want) in [
            (200, [names, total, silent, usd].concat()),
            (100, [names, total, silent].concat()),
            (70, [names, total].concat()),
            (60, names.to_owned()),
            (30, " · ✻ 2 · ❂ 1 · ⬡ 1".to_owned()),
            (5, String::new()),
        ] {
            assert_eq!(row(width), want, "{width}");
            assert!(text_width(&row(width)) <= width);
        }
        assert!(Fleet::default().row(None, 200).is_empty(), "nobody");
    }

    #[test]
    fn a_board_with_no_figure_says_no_data() {
        let fleet = Fleet::of(&[tile(
            AgentKey::Chat(PaneId::for_test(1)),
            used("codex", "", None),
        )]);
        let row = fleet.row(None, 200);
        let row: String = row.into_iter().map(|p| p.0).collect();
        assert_eq!(row, " · ❂ OpenAI 1 · these agents: no data");
    }
}

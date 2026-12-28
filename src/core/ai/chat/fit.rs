//! Fits the tool results of a turn to the context window. Pure: the tool loop
//! measures the request. Only results are cut, never the system prompt, the
//! user's messages or an error result; each cut keeps the part that matters
//! for its tool and says so in the text the model reads.

use std::collections::{HashMap, HashSet};

use super::adapters::ToolRound;
use crate::core::ai::tools::{hint, label};

/// Characters a cut result keeps at least.
pub const MIN_KEEP: usize = 400;
/// Room reserved in each cut for the marker line.
const MARKER_ROOM: usize = 100;

/// The text of each result before any cut, and how much of its body it
/// keeps now, by `(round, exchange)`.
#[derive(Default)]
pub struct Originals(HashMap<(usize, usize), (String, usize)>);

/// What was cut from one result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cut {
    pub name: String,
    /// Characters before and after.
    pub from: usize,
    pub to: usize,
}

/// Cuts the results of `rounds` by `need` more characters than they are cut
/// now (each body keeps at least [`MIN_KEEP`]), in proportion to its size.
/// Only the body inside the wrapper of `label::wrap` is cut: the opening tag,
/// the closing tag and the data note stay byte for byte, as does anything
/// before the wrapper. A result that is not exactly such a block, one that is
/// `protected` and one that starts a refusal or an unconfirmed hint are never
/// cut. Every cut starts from the original in `originals`, so a result holds
/// one marker with true numbers. The cuts that changed a result.
pub fn fit_results(
    rounds: &mut [ToolRound],
    protected: &HashSet<(usize, usize)>,
    originals: &mut Originals,
    need: usize,
) -> Vec<Cut> {
    let mut candidates = Vec::new();
    for (r, round) in rounds.iter().enumerate() {
        for (e, exchange) in round.exchanges.iter().enumerate() {
            let original = originals.0.get(&(r, e)).map_or(&exchange.result, |o| &o.0);
            let kept = [hint::REFUSED, hint::UNCONFIRMED]
                .iter()
                .any(|marker| original.starts_with(marker));
            if protected.contains(&(r, e)) || kept {
                continue;
            }
            if let Some(body) = label::body_range(original) {
                let len = original[body.clone()].chars().count();
                if len > MIN_KEEP + MARKER_ROOM {
                    candidates.push((r, e, body, len));
                }
            }
        }
    }
    let spare: usize = candidates.iter().map(|c| c.3 - MIN_KEEP).sum();
    // What earlier cuts already took; the markers of new ones are paid back.
    let was = |r, e| originals.0.get(&(r, e)).map(|o| o.1);
    let done: usize = (candidates.iter())
        .filter_map(|&(r, e, _, len)| Some(len - was(r, e)?))
        .sum();
    let fresh = (candidates.iter())
        .filter(|c| was(c.0, c.1).is_none())
        .count();
    let need = (need + done + MARKER_ROOM * fresh).min(spare);
    let mut cuts = Vec::new();
    for (r, e, body, len) in candidates {
        let keep = len - (len - MIN_KEEP) * need / spare;
        let entry = originals.0.entry((r, e));
        let (original, was) = entry.or_insert_with(|| (rounds[r].exchanges[e].result.clone(), len));
        // A cut is redone only when it deepens by more than rounding.
        if keep + MARKER_ROOM / 2 > *was {
            continue;
        }
        *was = keep;
        let name = rounds[r].exchanges[e].name.clone();
        let (head, tail) = (&original[..body.start], &original[body.end..]);
        let cut = format!(
            "{head}{}{tail}",
            shorten(&name, &original[body.clone()], keep)
        );
        cuts.push(Cut {
            name,
            from: original.chars().count(),
            to: cut.chars().count(),
        });
        rounds[r].exchanges[e].result = cut;
    }
    cuts
}

/// `body` cut to about `keep` characters, keeping what matters for tool
/// `name`: the end of a pane or a run, the start of anything else. The marker
/// has no tag in it and says how much went.
fn shorten(name: &str, body: &str, keep: usize) -> String {
    let total = body.chars().count();
    let marker = format!(
        "[... {} of {total} characters cut here to fit the context window ...]",
        total - keep
    );
    let at = |n: usize| body.char_indices().nth(n).map_or(body.len(), |(i, _)| i);
    if matches!(
        name,
        "read_pane" | "run_in_pane" | "run_command" | "run_shell"
    ) {
        let from = at(total - keep);
        // Start on a whole line when one begins soon.
        let skip = body[from..]
            .find('\n')
            .filter(|&i| i < 200)
            .map_or(0, |i| i + 1);
        format!("{marker}\n{}", &body[from + skip..])
    } else {
        format!("{}\n{marker}", &body[..at(keep)])
    }
}

/// The line the user sees for `cuts` made to fit `window` tokens.
pub fn notice(window: usize, cuts: &[Cut]) -> String {
    // Equal cuts are said once, with how many results they made.
    let mut groups: Vec<(&Cut, usize)> = Vec::new();
    for cut in cuts {
        match groups.iter_mut().find(|(seen, _)| *seen == cut) {
            Some((_, n)) => *n += 1,
            None => groups.push((cut, 1)),
        }
    }
    let shown: Vec<String> = (groups.iter().take(3))
        .map(|(c, n)| {
            let many = if *n > 1 {
                format!(" ({n} results)")
            } else {
                String::new()
            };
            format!("{} {} to {} characters{many}", c.name, c.from, c.to)
        })
        .collect();
    let more = groups.len().saturating_sub(3);
    let rest = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!(
        "tool output cut to fit the {window}-token window: {}{rest}",
        shown.join(", ")
    )
}

#[cfg(test)]
mod tests;

//! An answer that stops short (#439). A small local model sometimes ends its
//! answer with what it will do next ("I'll create the test next"), or sends
//! an empty one, and makes no call, so the turn ends with the step undone.
//! The loop asks it once to do the step or to sum up.

/// The system line a pane gets when the model was reminded.
pub const NEXT_STEP_NOTICE: &str =
    "the model said what it would do next without a tool call; it was asked to do it";

/// The message that follows the answer in the reminder request.
pub const NEXT_STEP_REMINDER: &str = "Your answer says what you will do next, but you made no tool call, so nothing happened. If a step the user asked for is still undone, call its tool now. If everything is done, reply with a one-line summary of what the tool results show.";

/// The system line a pane gets when an empty answer was answered.
pub const EMPTY_NOTICE: &str = "the model sent an empty answer; it was asked to go on";

/// The message that follows an empty answer in the reminder request.
pub const EMPTY_REMINDER: &str = "Your answer was empty. If a step the user asked for is still undone, call its tool now. If everything is done, reply with a one-line summary of what the tool results show.";

/// The system line a pane gets when a "ready for" sign-off was answered.
pub const STOPPED_NOTICE: &str = "the model stopped before finishing; it was asked to go on";

/// The message that follows a "ready for" sign-off in the reminder request.
pub const STOPPED_REMINDER: &str = "You stopped before finishing. If a step the user asked for is still undone, call its tool now. If everything is done, reply with a one-line summary of what the tool results show.";

/// The system line and the reminder for an answer that stopped short: an
/// empty one, or one that announces a next step. `None` for anything else.
pub fn go_on(text: &str) -> Option<(&'static str, &'static str)> {
    if text.trim().is_empty() {
        Some((EMPTY_NOTICE, EMPTY_REMINDER))
    } else if announced_step(text) {
        Some((NEXT_STEP_NOTICE, NEXT_STEP_REMINDER))
    } else if signed_off(text) && !handed_over(text) {
        Some((STOPPED_NOTICE, STOPPED_REMINDER))
    } else {
        None
    }
}

/// Words that announce an action the model is about to take, lowercased and
/// matched as whole words.
const STEPS: &[&str] = &[
    "i'll",
    "i will",
    "i need to",
    "i'm going to",
    "i am going to",
    "let me",
    "next i",
    "next step",
    "voy a",
    "vamos a",
    "ahora voy",
    "a continuación",
    "lo siguiente",
    "procedo a",
    "procederé",
];

/// A word after a step that makes it a courtesy, not an action: "I'll be
/// happy to help", "I'll wait for you", "I need to know", "let me explain".
const NOT_ACTIONS: &[&str] = &[
    "be",
    "help",
    "wait",
    "know",
    "summarize",
    "explain",
    "ayudar",
    "esperar",
    "explicar",
    "resumir",
    "dar",
];

/// Words that make the sentence an offer to the user, not a step left undone.
const OFFERS: &[&str] = &[
    "if you",
    "let me know",
    "do you want",
    "would you like",
    "si quieres",
    "si lo deseas",
    "si te parece",
];

/// Whether the last sentence of `text` announces an action the model is about
/// to take. A question, an offer or a courtesy to the user does not count.
pub fn announced_step(text: &str) -> bool {
    let text = without_tail(text);
    if text.is_empty() || text.ends_with('?') {
        return false;
    }
    let text = without_closings(text);
    if text.is_empty() || text.ends_with('?') {
        return false;
    }
    let words = words(last_sentence(text));
    if OFFERS
        .iter()
        .any(|offer| words.contains(&format!(" {offer} ")))
    {
        return false;
    }
    has_step(&words)
}

/// Whether `words` (see `words`) holds a step phrase followed by an action.
fn has_step(words: &str) -> bool {
    STEPS.iter().any(|step| {
        let step = format!(" {step} ");
        words.match_indices(&step).any(|(at, _)| {
            let next = words[at + step.len()..].split(' ').next().unwrap_or("");
            !next.is_empty() && !NOT_ACTIONS.contains(&next)
        })
    })
}

/// Words of a sign-off that hands the next step to the user, lowercased and
/// matched as whole words: "Ready for next steps.", "Listo para el commit."
const SIGN_OFFS: &[&str] = &[
    "ready for",
    "ready to",
    "listo para",
    "lista para",
    "listos para",
];

/// Whether the last sentence of `text` is a "ready for" sign-off. A question
/// does not count.
fn signed_off(text: &str) -> bool {
    let text = without_tail(text);
    if text.ends_with('?') {
        return false;
    }
    let text = without_closings(text);
    if text.ends_with('?') {
        return false;
    }
    let words = words(last_sentence(text));
    SIGN_OFFS
        .iter()
        .any(|sign_off| words.starts_with(&format!(" {sign_off} ")))
}

/// What after a sign-off hands finished work over, or only offers help, as
/// [`words`] has it. The whole rest of the sentence, nothing more.
const HAND_OVERS: &[&str] = &[
    "review",
    "your review",
    "your feedback",
    "the next task",
    "your next task",
    "use",
    "help",
    "help with anything else",
    "assist with your next task",
    "revisar",
    "tu revisión",
    "usar",
    "la siguiente tarea",
    "ayudarte",
];

/// Whole statements that the work is done, lowercased.
const DONE: &[&str] = &[
    "done",
    "all done",
    "finished",
    "committed",
    "changes committed",
    "commit created",
    "tests pass",
    "the tests pass",
    "all tests pass",
    "all the tests pass",
    "tests passed",
    "all tests passed",
    "the script is complete",
    "the task is complete",
    "hecho",
    "todo hecho",
    "terminado",
    "script terminado",
    "commit hecho",
    "commit creado",
    "tests en verde",
    "los tests pasan",
    "todos los tests pasan",
];

/// The courtesy closings that may follow a hand-over, whole, as [`words`] has
/// them. A longer one may admit what is left.
const WHOLE_CLOSINGS: &[&str] = &[
    "let me know if you need anything",
    "let me know if you need anything else",
    "let me know if you have any questions",
    "let me know if there's anything else",
    "let me know if there is anything else",
    "feel free to ask",
    "hope this helps",
    "hope that helps",
    "i hope this helps",
    "happy to help",
    "have a great day",
    "have a nice day",
    "si necesitas algo más",
    "si necesitas algo más dímelo",
    "si necesitas algo más avísame",
    "no dudes en preguntar",
    "espero que te sirva",
    "quedo atento",
    "quedo atenta",
];

/// The emoji that are only good news, with what modifies them.
fn is_good_news(c: char) -> bool {
    matches!(
        c,
        '✅' | '✔'
            | '✨'
            | '🎉'
            | '🚀'
            | '👍'
            | '😊'
            | '🙂'
            | '💪'
            | '🙌'
            | '\u{FE0F}'
            | '\u{1F3FB}'..='\u{1F3FF}'
    )
}

/// Whether a sign-off only hands finished work to the user: its sentence is one
/// of the [`HAND_OVERS`], and everything before it is made of [`DONE`]
/// statements and nothing else. It is a list of what is known to be safe, not
/// of what is not: any other word, mark, list or code block keeps the reminder.
fn handed_over(text: &str) -> bool {
    // Any other symbol, a cross or an hourglass, takes back what is said.
    if !text
        .chars()
        .all(|c| c.is_ascii() || c.is_alphanumeric() || is_good_news(c))
    {
        return false;
    }
    let mut text = without_tail(text);
    let mut last = last_sentence(text);
    while WHOLE_CLOSINGS.contains(&words(last).trim()) {
        let start = text.trim_end_matches(['.', '!']).len() - last.len();
        text = without_tail(&text[..start]);
        last = last_sentence(text);
    }
    let plain = |c: char| {
        c.is_alphanumeric() || c.is_whitespace() || ".!?,*'".contains(c) || is_good_news(c)
    };
    if !last.chars().all(plain) {
        return false;
    }
    let offered = words(last);
    let hands_over = SIGN_OFFS.iter().any(|sign_off| {
        offered
            .strip_prefix(&format!(" {sign_off} "))
            .is_some_and(|rest| HAND_OVERS.contains(&rest.trim_end()))
    });
    let is_done = |clause: &str| {
        DONE.contains(&clause)
            || clause
                .strip_prefix("committed as ")
                .is_some_and(|id| id.len() >= 4 && id.chars().all(|c| c.is_ascii_hexdigit()))
    };
    // `last` comes without its closing `.` or `!`.
    let start = text.trim_end_matches(['.', '!']).len() - last.len();
    let before = text[..start].to_lowercase();
    let mut clauses = before
        .split(['.', '!', ':', ';', ',', '\n'])
        .map(|clause| without_tail(clause.trim().trim_matches('*')).trim())
        .filter(|clause| !clause.is_empty() && !clause.chars().all(is_pictograph))
        .peekable();
    hands_over && clauses.peek().is_some() && clauses.all(is_done)
}

/// `text` without what trails the last real sentence, from a closed set:
/// whitespace, emoji and pictographic symbols (with their joiners, variation
/// selectors and skin tones), and a closing quote, bracket or `*`/`_` run
/// that follows a full stop or `!` ("I'll create the test next.**"). Anything
/// else stays: backticks, `-`, `—`, `…`, `#`, `/`, a closer after `?`, and the
/// marks `.`, `!`, `?`, `,`, `:` and `;`, so a "?" before the tail still makes
/// a question: "Shall I commit it? 😊".
fn without_tail(text: &str) -> &str {
    let is_blank = |c: char| c.is_whitespace() || is_pictograph(c);
    let mut text = text;
    loop {
        text = text.trim_end_matches(is_blank);
        let body = text.trim_end_matches(is_closer);
        if body.len() == text.len() {
            return text;
        }
        let before = body.trim_end_matches(is_blank);
        if !before.ends_with(['.', '!']) {
            return text;
        }
        text = before;
    }
}

/// Emoji, pictographic symbols and the chars that join or modify them.
fn is_pictograph(c: char) -> bool {
    matches!(c,
        '\u{1F000}'..='\u{1FAFF}'
        | '\u{2600}'..='\u{27BF}'
        | '\u{2B00}'..='\u{2BFF}'
        | '\u{2190}'..='\u{21FF}'
        | '\u{200B}' | '\u{200D}' | '\u{FE0E}' | '\u{FE0F}' | '\u{20E3}')
}

/// A closing quote, bracket or markdown emphasis mark.
fn is_closer(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{201D}' | '\u{2019}' | '\u{00BB}' | ')' | ']' | '}' | '*' | '_'
    )
}

/// Fixed forms of a courtesy closing, lowercased. One counts only at the start
/// of a sentence or of the clause after `,`, `:` or `;`, and only when that
/// part holds no step phrase. An open request ("let me know which file",
/// "feel free to run the tests") is not here: it hands control to the user.
const CLOSINGS: &[&str] = &[
    "let me know if you need",
    "let me know if you have",
    "let me know if you want",
    "let me know if you'd like",
    "let me know if there's",
    "let me know if there is",
    "let me know if anything",
    "feel free to ask",
    "feel free to reach out",
    "feel free to contact",
    "don't hesitate",
    "do not hesitate",
    "hope this helps",
    "hope that helps",
    "i hope this helps",
    "i hope that helps",
    "happy to help",
    "glad to help",
    "here to help",
    "have a great",
    "have a nice",
    "enjoy the",
    "enjoy your",
    "si necesitas",
    "si necesitás",
    "no dudes",
    "cualquier otra",
    "cualquier cosa",
    "cualquier duda",
    "espero que",
    "estoy aquí",
    "estoy aqui",
    "estoy a tu disposición",
    "quedo atento",
    "quedo atenta",
];

/// Whether `part` is a courtesy closing: it starts with a closing form and
/// announces no step.
fn is_closing(part: &str) -> bool {
    let words = words(part);
    CLOSINGS
        .iter()
        .any(|closing| words.starts_with(&format!(" {closing} ")))
        && !has_step(&words)
}

/// `text` without the courtesy closings at its end, so the sentence before
/// them is the one that counts: "I'll add the test. Let me know if you need
/// anything else." is still an announced step. A closing goes as a whole
/// sentence or as the clause after `,`, `:` or `;`; a closing that shares its
/// clause with a step stays ("Hope this helps, I'll now run pytest").
fn without_closings(text: &str) -> &str {
    let mut text = without_tail(text);
    loop {
        let body = text.trim_end_matches(['.', '!']);
        let last = last_sentence(text);
        let cut = if is_closing(last) {
            last.len()
        } else {
            match last.rfind([',', ':', ';']) {
                Some(at) if is_closing(&last[at + 1..]) => last.len() - at,
                _ => return text,
            }
        };
        text = without_tail(
            body[..body.len() - cut]
                .trim_end()
                .trim_end_matches([',', ':', ';']),
        );
    }
}

/// `text` lowercased, with punctuation as spaces and one space between words,
/// padded with a space on each side so a phrase matches whole words only.
fn words(text: &str) -> String {
    let text = text.to_lowercase().replace('\u{2019}', "'");
    let spaced: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect();
    format!(
        " {} ",
        spaced.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

/// The text after the last sentence end: a `.`, `!` or `?` followed by
/// whitespace, or a line break.
fn last_sentence(text: &str) -> &str {
    let body = text.trim_end_matches(['.', '!']);
    let start = body
        .char_indices()
        .rev()
        .find(|&(i, c)| {
            c == '\n'
                || (matches!(c, '.' | '!' | '?')
                    && body[i + c.len_utf8()..].starts_with(char::is_whitespace))
        })
        .map_or(0, |(i, c)| i + c.len_utf8());
    &body[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_that_ends_announcing_its_next_action_is_found() {
        for text in [
            "The tests haven't been created yet. The `tests` directory exists but contains no test files. I'll need to create a `test_fibonacci.py` file next.",
            "Created fibonacci.py. Now I will write the test.",
            "Next, I run pytest to check it.",
            "Let me create the test file.",
            "I’m going to commit the change.",
            "He creado el archivo. Ahora voy a crear el test.",
            "A continuación ejecuto pytest.",
            "Listo el script; lo siguiente es hacer el commit.",
            "I am going to create the test now.",
            "Next step: create test_fibonacci.py.",
            "Vamos a crear el test.",
            "I'll check whether it works if your env is set.",
        ] {
            assert!(announced_step(text), "{text}");
        }
    }

    #[test]
    fn a_summary_a_question_or_an_offer_is_not_an_announcement() {
        for text in [
            "✅ fibonacci.py has been successfully created in the worktree. Ready for next steps!",
            "Done: fibonacci.py and test_fibonacci.py are written and pytest passed.",
            "Shall I commit it?",
            "I'll commit it if you want. Do you want me to?",
            "If you want, I'll add more tests.",
            "Let me know if you need anything else.",
            "¿Quieres que haga el commit?",
            "Si quieres, voy a añadir más tests.",
            "",
            // #439 verifier: summaries and courtesies that announce nothing.
            "Now I have created fibonacci.py and the tests pass.",
            "I hope this helps! I'll be happy to help with anything else.",
            "Feel free to ask and I'll help.",
            "Shall I commit? I'll wait for your confirmation before committing.",
            "I need to know which Python version you use.",
            "Both files are written and pytest passed. Let me summarize: 2 files.",
            "Te voy a dar un ejemplo.",
        ] {
            assert!(!announced_step(text), "{text}");
        }
    }

    // #439: an empty answer gets its own words; a step announced gets the
    // next-step ones; anything else nothing.
    #[test]
    fn go_on_picks_the_reminder_for_an_empty_or_announcing_answer() {
        for empty in ["", "  \n\t"] {
            assert_eq!(
                go_on(empty),
                Some((EMPTY_NOTICE, EMPTY_REMINDER)),
                "{empty:?}"
            );
        }
        assert_eq!(
            go_on("I'll create the test next."),
            Some((NEXT_STEP_NOTICE, NEXT_STEP_REMINDER))
        );
        assert_eq!(go_on("Done: the test passed."), None);
    }

    // #439: qwen3:4b ends a turn it has not finished with "Ready for next
    // steps." or "Ready for commit."; a probe showed a reminder there makes it
    // call the next tool (3 of 3).
    #[test]
    fn a_ready_sign_off_stopped_before_finishing() {
        for text in [
            "test_fibonacci.py created and staged. Ready for next steps.",
            "✅ fibonacci.py has been successfully created in the worktree. Ready for next steps!",
            "Changes applied: `fibonacci.py` (+9). Ready for commit.",
            "Ready to commit.",
            "Archivo creado. Listo para el commit.",
        ] {
            assert_eq!(
                go_on(text),
                Some((STOPPED_NOTICE, STOPPED_REMINDER)),
                "{text}"
            );
        }
        for text in [
            "Ready for the commit?",
            "The ready flag is set in config.py.",
            "Done: committed as abc123.",
        ] {
            assert_eq!(go_on(text), None, "{text}");
        }
    }

    // #441: the reminder is dropped only for an answer that says, whole, that
    // the work is done and then hands it over.
    #[test]
    fn a_hand_over_after_only_done_statements_is_left_alone() {
        for text in [
            "All tests pass. Ready for review.",
            "Committed as abc123. Ready for the next task.",
            "The script is complete. Ready to use!",
            "Todo hecho: tests en verde. Listo para revisar.",
            "Done. Ready to help with anything else! 🚀",
            "**Done.** All tests passed.\n\nReady for your review.",
            "Los tests pasan. Commit creado. Listo para revisar.",
            "Tests pass, changes committed. Ready for review. Let me know if you need anything else.",
        ] {
            assert_eq!(go_on(text), None, "{text}");
        }
    }

    // Never worse than without the exclusion: anything else still reminds.
    #[test]
    fn a_hand_over_with_anything_else_before_it_still_reminds() {
        let before = [
            "The tests still need to be run.",
            "I haven't committed yet.",
            "I'm about to run the tests.",
            "Now running the tests...",
            "Tests will follow.",
            "Still to do: run pytest.",
            "Todavía no he hecho el commit.",
            "Ahora ejecutaré los tests.",
            "Próximo paso: ejecutar pytest.",
            "I will now run the tests.\n```\npytest\n```",
            "I'll run the tests now. Would that be okay?",
            "TODO:\n- [ ] run pytest",
            "## Siguientes pasos:\n- Crear los tests",
            "Falta:\n```\ngit commit -m done\n```",
            "I will now run the tests.",
            "Ahora voy a hacer el commit.",
            "I still need to commit.",
            "Next: run pytest.",
            "Falta hacer el commit.",
            "Pending:\n- commit the change\n- push it",
            "Not done.",
            "Almost done.",
            "Done?",
            "Done.\n- [ ] done",
            "Done.\n```\ndone\n```",
            "Pending: done.",
        ];
        let sign_offs = [
            "Ready for review.",
            "Listo para revisar.",
            "Ready to help!",
            "Listo para ayudarte.",
        ];
        for text in before {
            for sign_off in sign_offs {
                let answer = format!("{text}\n{sign_off}");
                assert!(go_on(&answer).is_some(), "{answer}");
            }
        }
        for text in [
            "Ready for review.",
            "Ready to help with anything else!",
            "Done. Ready to commit.",
            "Done. Ready for next steps.",
            "Done. Ready for review?  Ready for commit.",
            "Done. Ready to help commit the changes.",
            "Done. Ready to assist once you run the migration.",
            "Hecho. Listo para ayudarte a hacer el commit.",
            "Done. Ready for review once I commit.",
            "Done. Ready for review (not committed yet).",
        ] {
            assert!(go_on(text).is_some(), "{text}");
        }
        assert_eq!(go_on("Done. Ready for review?"), None);
    }

    // #441: a mark that says it failed or waits is no decoration.
    #[test]
    fn a_hand_over_with_an_emoji_that_is_not_good_news_still_reminds() {
        for text in [
            "Commit created ❌\nTests pass ✅\nReady for review.",
            "Tests pass ❌\nReady for review.",
            "Commit hecho ❌. Listo para revisar.",
            "Committed: ❌. Ready for review.",
            "Done. Ready for review ⚠️",
            "Done ⏳. Ready for review.",
            "Done. Ready for review :(",
        ] {
            assert!(go_on(text).is_some(), "{text}");
        }
        assert_eq!(go_on("Tests pass ✅\nDone 🎉. Ready for review. 👍🏽"), None);
    }

    // #441: only a whole known closing may follow the hand-over.
    #[test]
    fn a_closing_that_admits_something_still_reminds() {
        for text in [
            "Done. Ready for review. Let me know if you want me to fix the two failing tests.",
            "Tests pass. Ready for review. Let me know if you'd like me to commit, I have not done it yet.",
            "Hecho. Listo para revisar. Si necesitas que escriba los tests que faltan, dímelo.",
        ] {
            assert!(go_on(text).is_some(), "{text}");
        }
        for text in [
            "Done. Ready for review. Let me know if you have any questions. Hope this helps!",
            "Hecho. Listo para revisar. Si necesitas algo más, dímelo.",
        ] {
            assert_eq!(go_on(text), None, "{text}");
        }
    }

    // #441: a commit is named by at least four hex digits.
    #[test]
    fn committed_as_needs_an_id() {
        assert_eq!(go_on("Committed as abcd. Ready for review."), None);
        for id in ["abc", "a", "soon", "face it"] {
            let text = format!("Committed as {id}. Ready for review.");
            assert!(go_on(&text).is_some(), "{text}");
        }
    }

    // #442: a courtesy closing is not the step. It must neither be taken for
    // an announcement nor hide the announcement before it.
    #[test]
    fn a_courtesy_closing_does_not_hide_an_announced_step() {
        for text in [
            "I'll create the test next. Let me know if you need anything else.",
            "Created fibonacci.py. Now I will write the test. Feel free to ask if you have questions.",
            "Next step: create test_fibonacci.py. Hope this helps!",
            "Ahora voy a crear el test. Si necesitas algo más, dímelo.",
            "I'll run pytest now.\n\nDon't hesitate to ask.",
            "I'll create the test next. Feel free to ask. Let me know if you need anything else.",
            "I'll create the test, let me know if you need anything else.",
            "Ahora voy a crear el test. Si necesitás algo más, avisame.",
            "Ahora voy a crear el test. Cualquier cosa, avísame.",
            "Voy a crear el test. Estoy a tu disposición.",
            "Voy a crear el test. Estoy aqui si lo necesitas.",
        ] {
            assert!(announced_step(text), "{text}");
        }
    }

    #[test]
    fn a_courtesy_closing_is_not_an_announced_step() {
        for text in [
            "Done: both files are written. Don't hesitate to reach out.",
            "Let me know if you need anything else.",
            "Both files are written. I hope this helps! Let me know if you need anything else.",
            "Shall I commit it? Feel free to ask.",
            "Hecho. No dudes en pedirme lo que necesites.",
            "Hecho. Cualquier cosa, avísame. Estoy a tu disposición.",
        ] {
            assert!(!announced_step(text), "{text}");
            assert_eq!(go_on(text), None, "{text}");
        }
    }

    // A closing that shares its sentence with a real step does not hide it. The
    // old "...reach out, I'll respond right away." case is dropped on purpose:
    // it holds a step phrase, so it is read as on main (announced).
    #[test]
    fn a_closing_in_the_same_sentence_as_a_step_does_not_hide_it() {
        for text in [
            "Don't hesitate: I'll now run pytest",
            "Hope this helps, I'll now run pytest.",
            "I'll run pytest now, feel free to ask meanwhile.",
            "Don't hesitate to reach out, I'll respond right away.",
            "Now I'll run enjoy_tests.py",
        ] {
            assert!(announced_step(text), "{text}");
        }
    }

    // An open request hands control to the user: it is not a fixed closing, so
    // it is read as on main (not announced).
    #[test]
    fn an_open_request_to_the_user_is_not_stripped() {
        for text in [
            "I'll create the test next. Let me know which file to edit.",
            "I'll create the test next. Let me know whether to commit.",
            "I'll create the test next. Feel free to run the tests now.",
        ] {
            assert!(!announced_step(text), "{text}");
        }
    }

    #[test]
    fn a_sign_off_before_a_courtesy_closing_stopped_before_finishing() {
        assert_eq!(
            go_on("Changes applied. Ready for commit. Let me know if you need anything else."),
            Some((STOPPED_NOTICE, STOPPED_REMINDER))
        );
        assert_eq!(go_on("Done. Feel free to ask."), None);
    }

    // #442: emoji, symbols, decorative punctuation, closing quotes and
    // brackets after the last real sentence are not the end of the answer.
    #[test]
    fn a_decorative_tail_does_not_hide_an_announced_step() {
        for text in [
            "I'll create the test next. 😊",
            "I'll create the test next 🚀",
            "I'll create the test next.)",
            "\"I'll create the test next.\"",
            "(I'll create the test next.)",
            "**I'll create the test next.**",
            "I'll create the test next. Let me know if you need anything else. 😊",
            "I'll create the test next. Let me know if you need anything else 😊",
            "I'll create the test next. Feel free to ask! 🎉🎉",
            "Ahora voy a crear el test. Cualquier cosa, avísame 🙂",
            "I'll 🎉 create the test next.",
        ] {
            assert!(announced_step(text), "{text}");
        }
    }

    #[test]
    fn a_decorative_tail_does_not_make_a_step_of_a_non_step() {
        for text in [
            "Done: the test passed. 🎉",
            "Shall I commit it? 😊",
            "(Shall I commit it?)",
            "\"Shall I commit it?\"",
            "Let me know if you need anything else. 😊",
            "Let me know if you need anything else 😊",
            "Both files are written. I hope this helps! 😊 Let me know if you need anything else. 👍",
            "Done 🎉 the test passed.",
            "😊",
            "...",
        ] {
            assert!(!announced_step(text), "{text}");
            assert_eq!(go_on(text), None, "{text}");
        }
    }

    #[test]
    fn a_decorative_tail_does_not_hide_a_sign_off() {
        for text in [
            "Changes applied. Ready for commit. 🚀",
            "Changes applied. \"Ready for commit.\"",
            "Changes applied. (Ready for commit.)",
            "Changes applied. Ready for commit. Let me know if you need anything else. 😊",
            "Archivo creado. Listo para el commit 👍",
        ] {
            assert_eq!(
                go_on(text),
                Some((STOPPED_NOTICE, STOPPED_REMINDER)),
                "{text}"
            );
        }
        assert_eq!(go_on("Ready for the commit? 🤔"), None);
    }

    // The tail is a closed set: emoji and pictographs, and a closing quote,
    // bracket or `**` after a full stop or `!`. Nothing else.
    #[test]
    fn without_tail_strips_only_emoji_and_closers_after_a_full_stop() {
        for (text, want) in [
            ("Done. 😊", "Done."),
            ("Done.😊", "Done."),
            ("Done ✅ ✨ ❤", "Done"),
            ("Done. 👨\u{200d}👩\u{200d}👧", "Done."),
            ("Done. 👍🏽", "Done."),
            ("Done. ❤\u{fe0f}", "Done."),
            ("Done. 1\u{fe0f}\u{20e3}", "Done. 1"),
            ("Done.\u{200b}", "Done."),
            ("Done. \"", "Done."),
            ("Done.\u{201d}", "Done."),
            ("Done.)", "Done."),
            ("Done.]}", "Done."),
            ("**Done.**", "**Done."),
            ("Done! _", "Done!"),
            ("Done.\" 😊", "Done."),
            ("Done. » ", "Done."),
            // Kept: a closer not after `.` or `!`, and every other mark.
            ("Does it pass?\"", "Does it pass?\""),
            ("Ok? (ok?)", "Ok? (ok?)"),
            ("a \"quoted\"", "a \"quoted\""),
            ("Done. ```", "Done. ```"),
            ("Done.\n\n---", "Done.\n\n---"),
            ("Done —", "Done —"),
            ("Done …", "Done …"),
            ("Done。", "Done。"),
            ("Done！", "Done！"),
            ("Done ~ # / \\ > | % $", "Done ~ # / \\ > | % $"),
            ("Done, ", "Done,"),
            ("Shall I? ✅", "Shall I?"),
        ] {
            assert_eq!(without_tail(text), want, "{text:?}");
        }
    }

    #[test]
    fn a_joined_or_modified_emoji_tail_does_not_hide_a_step() {
        for text in [
            "I'll create the test next. 👨\u{200d}👩\u{200d}👧",
            "I'll create the test next. 👍🏽",
            "I'll create the test next. ❤\u{fe0f}",
            "I'll create the test next, hope this helps 😊",
            "Done.😊 I'll create the test next.",
            "Let me create the file.\n✅",
        ] {
            assert!(announced_step(text), "{text:?}");
        }
        assert!(!announced_step(
            "Shall I? ✅ Let me know if you need anything else"
        ));
    }

    // Read as on main: what is not in the closed set stays in the text.
    #[test]
    fn marks_outside_the_closed_set_are_read_as_before() {
        for text in [
            "I'll grep for `colou?r?`",
            "I'll run the test and see \"does it pass?\"",
            "I'll create the test next (ok?)",
        ] {
            assert!(announced_step(text), "{text:?}");
        }
        for text in [
            "Here it is:\n```python\nprint('I will run it')  # I'll do it\n```",
            "Done.\n```\nnext step: deploy\n```",
            "Run it:\n```\nlet me run pytest\n```",
            "I'll create the test next.\n\n---",
        ] {
            assert!(!announced_step(text), "{text:?}");
        }
    }

    #[test]
    fn a_closing_after_a_clause_mark_and_a_line_break_is_removed_whole() {
        assert_eq!(
            without_closings("Next step:\nLet me know if you need anything else."),
            "Next step"
        );
        assert_eq!(
            without_closings("Hello,\nLet me know if you need anything"),
            "Hello"
        );
    }

    // Only the end of the answer counts: an early "I'll" followed by the
    // work's result is not a step left undone.
    #[test]
    fn an_announcement_early_in_a_long_answer_does_not_count() {
        let text = format!(
            "I'll look at the folder first.\n\n{}\n\nAll three files are in place and the test passed.",
            "Details of the listing. ".repeat(20)
        );
        assert!(!announced_step(&text));
    }
}

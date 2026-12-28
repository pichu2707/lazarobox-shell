//! Just enough of bash's quoting to tell where a command starts, what its
//! words are and whether a quote is left open. It is no shell parser: what it
//! says can make lazarobox refuse or ask, never run something unasked.

use super::Refusal;

/// What the lexer found in one line.
#[derive(Default, Debug)]
pub(super) struct Line {
    /// The words of each simple command, without their quotes, those of
    /// substitutions and subshells included.
    pub(super) commands: Vec<Vec<String>>,
    /// The line has an operator, a redirect or a subshell outside quotes.
    pub(super) compound: bool,
}

/// The last part of a word that may be a path to a program.
pub(super) fn base_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Where the lexer is: inside what.
#[derive(Clone, Copy, PartialEq, Eq)]
enum In {
    Single,
    Double,
    /// `$'...'`, where a backslash escapes the quote.
    Ansi,
    Backtick,
    /// `(...)` and `$(...)`.
    Paren,
}

struct Lexer {
    line: Line,
    stack: Vec<In>,
    words: Vec<String>,
    word: Option<String>,
    /// The next word names the file of a redirect.
    target: bool,
}

impl Lexer {
    fn push(&mut self, c: char) {
        self.word.get_or_insert_default().push(c);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take()
            && !std::mem::take(&mut self.target)
        {
            self.words.push(word);
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.target = false;
        if !self.words.is_empty() {
            self.line.commands.push(std::mem::take(&mut self.words));
        }
    }

    /// An operator: it ends the command.
    fn operator(&mut self) {
        self.line.compound = true;
        self.end_command();
    }
}

pub(super) fn lex(command: &str) -> Result<Line, Refusal> {
    let mut lexer = Lexer {
        line: Line::default(),
        stack: Vec::new(),
        words: Vec::new(),
        word: None,
        target: false,
    };
    // Inside these a `#` may be no comment, and telling where they end takes a
    // whole parser: once one appears, nothing is skipped. Reading more can
    // only refuse or ask more.
    let comments = !["${", "((", "[[", "$["].iter().any(|s| command.contains(s));
    // Right after a `)` or a closing backtick, a `#` may continue a word.
    let mut closed = false;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        let glued = std::mem::take(&mut closed);
        match (lexer.stack.last().copied(), c) {
            (Some(In::Single), '\'') | (Some(In::Ansi), '\'') | (Some(In::Double), '"') => {
                lexer.stack.pop();
            }
            (Some(In::Single), c) => lexer.push(c),
            (_, '\\') => lexer.push(chars.next().unwrap_or('\\')),
            (Some(In::Ansi), c) => lexer.push(c),
            (inside, '`') => {
                if inside == Some(In::Backtick) {
                    lexer.stack.pop();
                    closed = true;
                } else {
                    lexer.stack.push(In::Backtick);
                }
                lexer.operator();
            }
            (_, '$') if chars.next_if_eq(&'(').is_some() => {
                lexer.stack.push(In::Paren);
                lexer.operator();
            }
            (Some(In::Double), c) => lexer.push(c),
            (_, '$') if chars.next_if_eq(&'\'').is_some() => {
                lexer.stack.push(In::Ansi);
                lexer.word.get_or_insert_default();
            }
            (_, '\'') => {
                lexer.stack.push(In::Single);
                lexer.word.get_or_insert_default();
            }
            (_, '"') => {
                lexer.stack.push(In::Double);
                lexer.word.get_or_insert_default();
            }
            (inside, '#') if comments && !glued && lexer.word.is_none() => {
                // A comment: to the end of the line, or of the backticks.
                while chars
                    .next_if(|&c| !(inside == Some(In::Backtick) && c == '`'))
                    .is_some()
                {}
            }
            (_, '<' | '>') => {
                // `<<<` gives a word to the program: it stays one of its words.
                let mut file = true;
                if c == '<' && chars.next_if_eq(&'<').is_some() {
                    if chars.next_if_eq(&'<').is_none() {
                        return Err(if command.contains("((") {
                            Refusal::Shift
                        } else {
                            Refusal::Heredoc
                        });
                    }
                    file = false;
                }
                while chars.next_if(|&c| matches!(c, '>' | '&' | '|')).is_some() {}
                lexer.line.compound = true;
                // `2>` names a descriptor, not a word.
                let digits = |w: &String| w.bytes().all(|b| b.is_ascii_digit());
                if lexer.word.as_ref().is_some_and(digits) {
                    lexer.word = None;
                }
                lexer.end_word();
                lexer.target = file;
            }
            (_, '&') if chars.peek() == Some(&'>') => lexer.end_word(),
            (_, ';' | '&' | '|') => lexer.operator(),
            (_, '(') => {
                lexer.stack.push(In::Paren);
                lexer.operator();
            }
            (inside, ')') => {
                if inside == Some(In::Paren) {
                    lexer.stack.pop();
                }
                closed = true;
                lexer.operator();
            }
            (_, ' ') => lexer.end_word(),
            (_, c) => lexer.push(c),
        }
    }
    let open = |frame: &In| !matches!(frame, In::Paren);
    if lexer.stack.iter().any(open) {
        return Err(Refusal::Quotes);
    }
    lexer.end_command();
    Ok(lexer.line)
}

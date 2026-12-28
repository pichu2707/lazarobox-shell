//! Output sanitizer for text coming from an engine. A byte front end
//! (`Utf8Stream`) feeds a stateful `StreamSanitizer`, so an escape sequence or
//! a UTF-8 character split across chunks is handled as if it were whole.

/// Bidirectional and zero-width format characters: invisible, and able to
/// reorder or hide the text around them. Includes the line and paragraph
/// separators, the soft hyphen, the Mongolian vowel separator, the word joiner
/// and invisible operators, the deprecated U+206A..U+206F controls, the
/// interlinear annotation marks, the tag block and the code points Unicode
/// keeps for more characters of this kind, which a terminal does not draw.
///
/// This is the one shared set: every place that drops "invisible" text starts
/// from it. It keeps U+FE0F and the other variation selectors, see
/// [`is_filler`].
pub(crate) fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00ad}'
            | '\u{061c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e00ff}'
            | '\u{e01f0}'..='\u{e0fff}'
    )
}

/// U+1F3F4, the base of the England, Scotland and Wales flag emoji.
const BLACK_FLAG: char = '\u{1f3f4}';

/// The tag sequences that complete a real flag after [`BLACK_FLAG`]: `gbeng`,
/// `gbsct` and `gbwls` as tag letters, then the cancel tag U+E007F.
const FLAG_TAGS: [&str; 3] = [
    "\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
    "\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}",
    "\u{e0067}\u{e0062}\u{e0077}\u{e006c}\u{e0073}\u{e007f}",
];

/// `text` without its [`is_format`] characters, except the exact tag sequence
/// of the England, Scotland or Wales flag right after U+1F3F4. Every other
/// tag character is dropped, so no hidden text rides along with a flag.
pub(crate) fn drop_format(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if c == BLACK_FLAG {
            out.push(c);
            if let Some(tags) = FLAG_TAGS.iter().find(|t| rest.starts_with(**t)) {
                out.push_str(tags);
                rest = &rest[tags.len()..];
            }
        } else if !is_format(c) {
            out.push(c);
        }
    }
    out
}

/// Characters that draw as nothing or as a blank but are not in
/// [`is_format`], because ordinary text needs some of them (U+FE0F makes an
/// emoji): the combining grapheme joiner, Hangul and Khmer fillers, the
/// Mongolian free variation selectors, variation selectors, the braille blank,
/// the half-width filler, the shorthand-format and musical invisibles. Callers
/// that must hold text to the strictest rule (file names, file content, tool
/// output) drop these as well as the format set.
pub(crate) fn is_filler(c: char) -> bool {
    matches!(
        c,
        '\u{034f}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{ffa0}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

/// Longest unterminated string sequence (OSC, DCS, APC, PM, SOS) that is
/// swallowed, in characters.
pub(crate) const STRING_CAP: usize = 4096;

/// Longest run of CSI parameters and intermediates that is swallowed, in
/// characters, before the sequence is abandoned. The same cap applies to the
/// intermediates and repeated ESCs of a two-character escape sequence.
///
/// Once the cap is reached the sequence is abandoned and the remaining
/// characters are processed as ordinary text, so the rest of the parameter
/// bytes and the final byte of a very long CSI show up as plain text. That is
/// harmless: the escape itself is gone and every control is still dropped.
pub(crate) const CSI_CAP: usize = 256;

/// Where the sanitizer is inside an escape sequence.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum State {
    #[default]
    Ground,
    /// After ESC: the next character picks the sequence; `seen` counts the
    /// intermediates and repeated ESCs swallowed.
    Esc { seen: usize },
    /// Inside CSI parameters, up to the final byte; `seen` counts the
    /// parameter and intermediate characters swallowed, and `first` is whether
    /// they say the first column to a `G`.
    Csi { seen: usize, first: bool },
    /// Inside a string sequence; `osc` also ends at BEL.
    Str { osc: bool },
    /// ESC seen inside a string: `\` ends it, anything else aborts it.
    StrEsc { osc: bool },
}

/// Strips terminal escapes, control and format characters from text, keeping
/// `\n` and `\t`. Stateful across `push` calls.
#[derive(Default)]
pub struct StreamSanitizer {
    state: State,
    /// String-sequence characters swallowed since the last ordinary text.
    /// It survives restarts (`ESC ] ESC ]`), so chaining sequences cannot get
    /// around `STRING_CAP`.
    swallowed: usize,
    /// Carriage returns outside a sequence are kept, not dropped, and a jump to
    /// the first column (`ESC [ G`, `ESC [ 1 G`) gives one.
    returns: bool,
}

impl StreamSanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A sanitizer that keeps the carriage returns, for a view that reads
    /// them as "this line is redrawn".
    pub fn keeping_returns() -> Self {
        Self {
            returns: true,
            ..Self::default()
        }
    }

    pub fn push(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            self.step(c, &mut out);
        }
        out
    }

    /// Ends the stream: an unterminated sequence is dropped.
    pub fn finish(&mut self) {
        self.state = State::Ground;
        self.swallowed = 0;
    }

    fn step(&mut self, c: char, out: &mut String) {
        match self.state {
            State::Ground => match c {
                '\u{1b}' => self.state = State::Esc { seen: 0 },
                '\n' | '\t' => self.emit(c, out),
                // Not ordinary text: the string budget is not refilled.
                '\r' if self.returns => out.push(c),
                _ if c.is_control() || is_format(c) => {}
                _ => self.emit(c, out),
            },
            State::Esc { seen } => match c {
                '[' => {
                    self.state = State::Csi {
                        seen: 0,
                        first: true,
                    }
                }
                ']' => self.open_string(true),
                'P' | '_' | '^' | 'X' => self.open_string(false),
                '\u{1b}' | '\u{20}'..='\u{2f}' if seen + 1 >= CSI_CAP => self.state = State::Ground,
                '\u{1b}' | '\u{20}'..='\u{2f}' => self.state = State::Esc { seen: seen + 1 },
                '\u{30}'..='\u{7e}' => self.state = State::Ground,
                _ => {
                    self.state = State::Ground;
                    self.step(c, out);
                }
            },
            State::Csi { seen, first } => match c {
                '\u{20}'..='\u{3f}' if seen + 1 >= CSI_CAP => self.state = State::Ground,
                '\u{20}'..='\u{3f}' => {
                    self.state = State::Csi {
                        seen: seen + 1,
                        first: seen == 0 && matches!(c, '0' | '1'),
                    }
                }
                'G' if first && self.returns => {
                    self.state = State::Ground;
                    out.push('\r');
                }
                '\u{40}'..='\u{7e}' => self.state = State::Ground,
                _ => {
                    self.state = State::Ground;
                    self.step(c, out);
                }
            },
            State::Str { osc } => match c {
                '\u{9c}' => self.state = State::Ground,
                '\u{7}' if osc => self.state = State::Ground,
                '\u{1b}' => self.swallow(State::Esc { seen: 0 }, State::StrEsc { osc }),
                _ => self.swallow(State::Ground, State::Str { osc }),
            },
            State::StrEsc { .. } => match c {
                '\\' => self.state = State::Ground,
                _ => {
                    self.state = State::Esc { seen: 0 };
                    self.step(c, out);
                }
            },
        }
    }

    /// Ordinary text refills the string budget.
    fn emit(&mut self, c: char, out: &mut String) {
        self.swallowed = 0;
        out.push(c);
    }

    /// Starts a string sequence unless the budget is already spent.
    fn open_string(&mut self, osc: bool) {
        self.state = if self.swallowed >= STRING_CAP {
            State::Ground
        } else {
            State::Str { osc }
        };
    }

    /// Counts one swallowed character; once `STRING_CAP` is reached the
    /// sequence is abandoned and the state becomes `spent`.
    fn swallow(&mut self, spent: State, next: State) {
        self.swallowed += 1;
        self.state = if self.swallowed < STRING_CAP {
            next
        } else {
            spent
        };
    }
}

/// Decodes a byte stream to text, carrying an incomplete character across
/// chunks. Invalid bytes, and a cut tail at the end, become U+FFFD.
#[derive(Default)]
pub struct Utf8Stream {
    /// An incomplete character cut by the previous chunk (3 bytes or less).
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut rest = self.pending.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    out.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (valid, tail) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{fffd}');
                            rest = &tail[n..];
                        }
                        None => {
                            rest = tail;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }

    /// Ends the stream: a cut character becomes U+FFFD.
    pub fn finish(&mut self) -> String {
        if std::mem::take(&mut self.pending).is_empty() {
            String::new()
        } else {
            "\u{fffd}".into()
        }
    }
}

/// The fewest blanks in a row that [`visible`] counts instead of drawing.
const BLANK_RUN: usize = 16;

/// `text` as one line with nothing taken out, for what the user approves:
/// newlines, tabs, controls, escapes, format and invisible characters and
/// spaces that are not the ASCII one are written as `⟨U+001B⟩`. A run of
/// [`BLANK_RUN`] blanks or more, which would push the rest out of sight, is
/// said as `⟨300 spaces⟩`. [`clean`] drops characters instead, and after
/// `ESC ]` it drops ordinary text too, which a shell would still run.
pub(crate) fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blanks = Vec::new();
    for c in text.chars() {
        if c != '\n' && (c.is_whitespace() || is_format(c) || is_filler(c)) {
            blanks.push(c);
            continue;
        }
        write_blanks(&mut out, &mut blanks);
        write_visible(&mut out, c);
    }
    write_blanks(&mut out, &mut blanks);
    out
}

fn write_blanks(out: &mut String, blanks: &mut Vec<char>) {
    let count = blanks.len();
    if count < BLANK_RUN {
        blanks.iter().for_each(|&c| write_visible(out, c));
    } else if blanks.iter().all(|&c| c == ' ') {
        out.push_str(&format!("⟨{count} spaces⟩"));
    } else {
        out.push_str(&format!("⟨{count} blank characters⟩"));
    }
    blanks.clear();
}

fn write_visible(out: &mut String, c: char) {
    let hidden = c.is_control() || is_format(c) || is_filler(c);
    match c {
        '\n' => out.push_str("⟨newline⟩"),
        '\t' => out.push_str("⟨tab⟩"),
        _ if hidden || (c != ' ' && c.is_whitespace()) => {
            out.push_str(&format!("⟨U+{:04X}⟩", u32::from(c)));
        }
        _ => out.push(c),
    }
}

/// Sanitizes a whole string.
pub fn clean(text: &str) -> String {
    let mut sanitizer = StreamSanitizer::new();
    let out = sanitizer.push(text);
    sanitizer.finish();
    out
}

/// Shortest run that is taken for a secret by its length alone.
const SECRET_RUN: usize = 20;

/// Shortest run starting like a known token (`ghp_`, `AKIA`, `eyJ`, ...).
const PREFIXED_RUN: usize = 8;

/// Shortest base64 run with only `/` as its mark (no `+` or `=`).
const SLASH_RUN: usize = 32;

/// Prefixes of API keys and session tokens that are secrets at any length.
const KEY_PREFIXES: [&str; 2] = ["sk-", "sess-"];

/// Prefixes of well-known tokens: GitHub (`ghp_`, `gho_`, `ghs_`,
/// `github_pat_`), GitLab (`glpat-`), Slack (`xox`), AWS (`AKIA`) and JWTs
/// (`eyJ`).
const TOKEN_PREFIXES: [&str; 8] = [
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xox",
    "AKIA",
    "eyJ",
];

/// Authentication schemes whose next word is a credential.
const SCHEMES: [&str; 2] = ["bearer", "basic"];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn is_base64_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')
}

fn token_secret(run: &str) -> bool {
    // A long run of only lower case and `_` is an error code
    // (`context_length_exceeded`), not a key.
    let code = run.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    (run.len() >= SECRET_RUN && !code)
        || KEY_PREFIXES.iter().any(|p| run.starts_with(p))
        || (run.len() >= PREFIXED_RUN && TOKEN_PREFIXES.iter().any(|p| run.starts_with(p)))
}

fn base64_secret(run: &str) -> bool {
    if run.len() < SECRET_RUN {
        return false;
    }
    if run.contains(['+', '=']) {
        return true;
    }
    // Only `/`: a path looks the same, so ask for more (a long run that does
    // not start with `/` and mixes upper case, lower case and digits).
    run.len() >= SLASH_RUN
        && !run.starts_with('/')
        && run.contains('/')
        && run.chars().any(|c| c.is_ascii_uppercase())
        && run.chars().any(|c| c.is_ascii_lowercase())
        && run.chars().any(|c| c.is_ascii_digit())
}

/// Replaces every maximal run of `class` characters for which `secret` holds.
fn redact_runs(text: &str, class: fn(char) -> bool, secret: fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let word = rest.starts_with(class);
        let end = rest.find(|c: char| class(c) != word).unwrap_or(rest.len());
        let (piece, tail) = rest.split_at(end);
        out.push_str(if word && secret(piece) { "…" } else { piece });
        rest = tail;
    }
    out
}

/// `scheme://user:pass@host` becomes `scheme://…@host`.
fn redact_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
            .unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(user) => {
                out.push('…');
                rest = &tail[user..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// The word of `token` that names a scheme, if it is one: the last piece
/// once quotes, braces, colons, commas and semicolons are split off.
fn is_scheme(token: &str) -> bool {
    token
        .rsplit(['"', '\'', '{', '}', ':', ',', ';'])
        .find(|piece| !piece.is_empty())
        .is_some_and(|piece| SCHEMES.iter().any(|s| piece.eq_ignore_ascii_case(s)))
}

/// A word after a scheme is taken for the credential when it is 8 or more
/// characters long or holds a digit, `.`, `=`, `+`, `/` or `-`.
fn looks_like_credential(word: &str) -> bool {
    word.len() >= PREFIXED_RUN
        || word
            .chars()
            .any(|c| c.is_ascii_digit() || matches!(c, '.' | '=' | '+' | '/' | '-'))
}

/// The word after `Bearer` or `Basic` becomes `…` when it looks like one.
fn redact_schemes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_scheme = false;
    let mut rest = text;
    while !rest.is_empty() {
        let blank = rest.starts_with(char::is_whitespace);
        let end = rest
            .find(|c: char| c.is_whitespace() != blank)
            .unwrap_or(rest.len());
        let (piece, tail) = rest.split_at(end);
        if blank {
            out.push_str(piece);
        } else if after_scheme {
            // Prose after the word (`Basic usage`) is not a credential.
            out.push_str(if looks_like_credential(piece) {
                "…"
            } else {
                piece
            });
            after_scheme = false;
        } else {
            out.push_str(piece);
            after_scheme = is_scheme(piece);
        }
        rest = tail;
    }
    out
}

/// Replaces what looks like a credential with `…`, for text a CLI printed
/// and the user will see. It covers exactly:
///
/// - the userinfo of a URL (`scheme://user:pass@host` gives `scheme://…@host`);
/// - the word after the schemes `Bearer` and `Basic`, in any case, through
///   quotes, braces, colons, commas and semicolons (`"Bearer"`, `Bearer:`,
///   `{"Authorization":"Bearer x1"}`), when it is 8 or more characters or
///   holds a digit, `.`, `=`, `+`, `/` or `-` (`Basic usage` is prose);
/// - a run of letters, digits, `+`, `/` and `=` of 20 or more characters that
///   holds `+` or `=`, or one of 32 or more with `/` only, that does not start
///   with `/` and mixes upper case, lower case and digits (so paths stay);
/// - a run of letters, digits, `_` and `-` of 20 or more characters, unless it
///   is only lower case and `_` (an error code such as `invalid_request_error`);
/// - a run starting with `sk-` or `sess-`, at any length;
/// - a run of 8 or more characters starting with `ghp_`, `gho_`, `ghs_`,
///   `github_pat_`, `glpat-`, `xox`, `AKIA` or `eyJ`.
///
/// Nothing else is changed: a secret in another shape is not caught.
pub fn redact_tokens(text: &str) -> String {
    let text = redact_userinfo(text);
    let text = redact_schemes(&text);
    let text = redact_runs(&text, is_base64_char, base64_secret);
    redact_runs(&text, is_token_char, token_secret)
}

#[cfg(test)]
mod tests;

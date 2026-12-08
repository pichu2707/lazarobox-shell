//! The one-line text field of the board: a title being typed. Pure: the keys
//! act on its state and the app does the rest.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::core::ai::chat::composer::Composer;

/// The most characters typed; the title rules cut it further when it is saved.
pub const CAP: usize = 512;

/// What a key did to the field.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Edited; the field stays open.
    Typing,
    /// A key the field did not take, or a character past [`CAP`]; the field
    /// stays open.
    Ignored,
    /// Enter: this is the text.
    Submit(String),
    /// Esc or Ctrl+C: the field is dropped.
    Cancel,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Field {
    line: Composer,
}

impl Field {
    /// A field holding `text` as one line, the cursor at its end.
    pub fn new(text: &str) -> Field {
        let mut line = Composer::with_cap(CAP);
        line.paste(&text.replace(['\r', '\n'], " "));
        Field { line }
    }

    pub fn text(&self) -> String {
        self.line.text()
    }

    /// The part of the line to draw in `width` columns and the cursor column.
    pub fn window(&self, width: usize) -> (String, usize) {
        self.line.window(width)
    }

    /// One key. A held key edits but never decides.
    pub fn on_key(&mut self, key: &KeyEvent, held: bool) -> Outcome {
        let (code, mods) = (key.code, key.modifiers);
        let plain = mods - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let cancel = (code, mods) == (KeyCode::Esc, KeyModifiers::NONE)
            || (code, mods) == (KeyCode::Char('c'), KeyModifiers::CONTROL);
        match code {
            _ if cancel => {
                return if held {
                    Outcome::Typing
                } else {
                    Outcome::Cancel
                };
            }
            KeyCode::Enter if mods == KeyModifiers::NONE => {
                return if held {
                    Outcome::Typing
                } else {
                    Outcome::Submit(self.text())
                };
            }
            KeyCode::Char(c) if plain => {
                if self.line.len() >= CAP {
                    return Outcome::Ignored;
                }
                self.line.insert(c);
            }
            KeyCode::Backspace if plain => self.line.backspace(),
            KeyCode::Delete if plain => self.line.delete(),
            KeyCode::Left if plain => self.line.left(),
            KeyCode::Right if plain => self.line.right(),
            KeyCode::Home if plain => self.line.home(),
            KeyCode::End if plain => self.line.end(),
            _ => return Outcome::Ignored,
        }
        Outcome::Typing
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    fn press(field: &mut Field, code: KeyCode) -> Outcome {
        field.on_key(&KeyEvent::new(code, KeyModifiers::NONE), false)
    }

    fn type_text(field: &mut Field, text: &str) {
        for c in text.chars() {
            press(field, KeyCode::Char(c));
        }
    }

    #[test]
    fn cap_512() {
        let mut field = Field::new("");
        type_text(&mut field, &"x".repeat(600));
        assert_eq!(field.text().chars().count(), CAP);
        assert_eq!(CAP, 512);
        assert_eq!(Field::new(&"y".repeat(900)).text().chars().count(), CAP);
    }

    #[test]
    fn no_control_chars() {
        let mut field = Field::new("");
        type_text(&mut field, "a\u{1b}b\u{7}c\u{202e}d");
        assert_eq!(field.text(), "abcd");
        assert_eq!(Field::new("x\ny\tz").text(), "x y z");
        let ctrl = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        assert_eq!(field.on_key(&ctrl, false), Outcome::Ignored);
        assert_eq!(field.text(), "abcd");
    }

    #[test]
    fn cursor_moves() {
        let mut field = Field::new("abc");
        press(&mut field, KeyCode::Left);
        press(&mut field, KeyCode::Char('X'));
        assert_eq!(field.text(), "abXc");
        press(&mut field, KeyCode::Home);
        press(&mut field, KeyCode::Delete);
        assert_eq!(field.text(), "bXc");
        press(&mut field, KeyCode::End);
        press(&mut field, KeyCode::Backspace);
        assert_eq!(field.text(), "bX");
        assert_eq!(field.window(10), ("bX".to_owned(), 2));
    }

    #[test]
    fn enter_submits_esc_cancels_and_a_hold_never_decides() {
        let mut field = Field::new("hi");
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(field.on_key(&enter, true), Outcome::Typing);
        assert_eq!(field.on_key(&enter, false), Outcome::Submit("hi".into()));
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(field.on_key(&esc, true), Outcome::Typing);
        assert_eq!(field.on_key(&esc, false), Outcome::Cancel);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(field.on_key(&ctrl_c, false), Outcome::Cancel);
    }
}

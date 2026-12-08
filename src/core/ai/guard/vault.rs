//! The personal values of one conversation and the placeholders that stand
//! for them. RAM only: it is never serialised, logged or printed.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::core::ai::memory::local::pii::PiiKind;

/// The most values a vault holds. Past it a new value gets the one-way label
/// (`[EMAIL]`), which fails closed.
const CAP: usize = 4096;

/// The vault of one pane. A std mutex: never held across an `.await`.
pub type SessionGuard = Arc<Mutex<Vault>>;

/// Placeholders for personal values: each kind is numbered from 1 in order of
/// first appearance, and a placeholder restores to the exact spelling it
/// stands for.
#[derive(Default)]
pub struct Vault {
    by_key: HashMap<(PiiKind, String), usize>,
    values: [Vec<String>; 5],
    /// A value was masked one way because the vault was full.
    overflowed: bool,
    /// The user was told about it.
    told: bool,
}

/// The vault of `guard`. A poisoned lock still opens: the vault holds no
/// invariant a panic could break.
pub fn open(guard: &SessionGuard) -> MutexGuard<'_, Vault> {
    guard.lock().unwrap_or_else(PoisonError::into_inner)
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Vault({} entries)", self.len())
    }
}

impl Vault {
    /// How many values the vault holds.
    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// The placeholder of `value`, `[EMAIL_1]`: the same one for the same
    /// spelling, another for each other spelling, so a restore always gives
    /// back the exact text the user wrote. The one-way label when the vault is
    /// full.
    pub fn placeholder(&mut self, kind: PiiKind, value: &str) -> String {
        let key = (kind, value.to_owned());
        let n = match self.by_key.get(&key) {
            Some(&n) => n,
            None if self.len() >= CAP => {
                self.overflowed = true;
                return kind.label().to_owned();
            }
            None => {
                let list = &mut self.values[kind as usize];
                list.push(value.to_owned());
                self.by_key.insert(key, list.len());
                list.len()
            }
        };
        format!("[{}_{n}]", kind.tag())
    }

    /// Whether the one-way labels have started and nobody was told yet: true
    /// once per vault, so the pane says it once per conversation.
    pub fn take_full_notice(&mut self) -> bool {
        let first = self.overflowed && !self.told;
        self.told |= first;
        first
    }

    /// Forgets every value and says how many there were.
    pub fn take(&mut self) -> usize {
        let held = self.len();
        *self = Self::default();
        held
    }

    /// The value behind `[KIND_n]`, in the spelling it was seen.
    pub fn value(&self, kind: PiiKind, n: usize) -> Option<&str> {
        let at = n.checked_sub(1)?;
        self.values[kind as usize].get(at).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_is_numbered_from_one_by_first_appearance() {
        let mut v = Vault::default();
        assert_eq!(v.placeholder(PiiKind::Email, "a@x.com"), "[EMAIL_1]");
        assert_eq!(v.placeholder(PiiKind::Email, "b@x.com"), "[EMAIL_2]");
        assert_eq!(
            v.placeholder(PiiKind::Phone, "+34 600 123 456"),
            "[PHONE_1]"
        );
        assert_eq!(v.placeholder(PiiKind::Email, "c@x.com"), "[EMAIL_3]");
        assert_eq!(v.len(), 4);
    }

    #[test]
    fn the_same_spelling_gets_the_same_placeholder_and_another_spelling_its_own() {
        let mut v = Vault::default();
        let cases = [
            (PiiKind::Email, "Ana@Example.com", "ana@example.COM"),
            (PiiKind::Phone, "+34 600-123-456", "34600123456"),
            (PiiKind::Card, "4111 1111 1111 1111", "4111-1111-1111-1111"),
            (
                PiiKind::Iban,
                "es91 2100 0418 4502 0005 1332",
                "ES9121000418450200051332",
            ),
            (PiiKind::Id, "12345678-z", "12345678Z"),
        ];
        for (kind, first, second) in cases {
            let one = v.placeholder(kind, first);
            assert_eq!(v.placeholder(kind, first), one, "{kind:?} idempotent");
            assert_ne!(v.placeholder(kind, second), one, "{kind:?} {second}");
        }
        assert_eq!(v.len(), 10);
    }

    #[test]
    fn every_spelling_restores_to_exactly_itself() {
        let mut v = Vault::default();
        v.placeholder(PiiKind::Email, "Ana@Example.com");
        v.placeholder(PiiKind::Email, "ana@example.com");
        assert_eq!(v.value(PiiKind::Email, 1), Some("Ana@Example.com"));
        assert_eq!(v.value(PiiKind::Email, 2), Some("ana@example.com"));
        assert_eq!(v.value(PiiKind::Email, 3), None);
        assert_eq!(v.value(PiiKind::Phone, 1), None);
        assert_eq!(v.value(PiiKind::Email, 0), None);
    }

    #[test]
    fn past_the_cap_a_new_value_gets_the_one_way_label() {
        let mut v = Vault::default();
        for n in 0..CAP {
            v.placeholder(PiiKind::Email, &format!("u{n}@x.com"));
        }
        assert_eq!(v.len(), CAP);
        assert_eq!(v.placeholder(PiiKind::Email, "late@x.com"), "[EMAIL]");
        assert_eq!(v.placeholder(PiiKind::Email, "u0@x.com"), "[EMAIL_1]");
        assert_eq!(v.len(), CAP);
    }

    // S-cap: the one-way labels are said once, after the first one is used.
    #[test]
    fn the_first_one_way_label_is_reported_once() {
        let mut v = Vault::default();
        for n in 0..CAP {
            v.placeholder(PiiKind::Email, &format!("u{n}@x.com"));
        }
        assert!(!v.take_full_notice(), "full but nothing masked one way yet");
        v.placeholder(PiiKind::Email, "late@x.com");
        assert!(v.take_full_notice());
        v.placeholder(PiiKind::Phone, "+34 600 123 456");
        assert!(!v.take_full_notice(), "told once");
        v.take();
        assert!(!v.take_full_notice(), "a cleared vault starts over");
    }

    #[test]
    fn debug_never_prints_a_value() {
        let mut v = Vault::default();
        v.placeholder(PiiKind::Email, "secret@x.com");
        assert_eq!(format!("{v:?}"), "Vault(1 entries)");
    }
}

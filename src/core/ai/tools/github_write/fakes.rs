//! Texts with fake secrets for the tests, put together when they run: no
//! literal holds the name of a secret beside a value, so a scanner of the
//! sources has nothing to find.

/// The names of a secret, one mark each.
const NAMES: [(&str, &str); 11] = [
    ("§p", concat!("pass", "word")),
    ("§P", concat!("Pass", "word")),
    ("§W", concat!("PASS", "WORD")),
    ("§t", concat!("to", "ken")),
    ("§O", concat!("To", "ken")),
    ("§T", concat!("TO", "KEN")),
    ("§S", concat!("Sec", "rets")),
    ("§K", "KEY"),
    ("§k", "Key"),
    ("§A", "AUTH"),
    ("§b", "Bearer"),
];

/// How a token, a key or the user of a URL starts, and how a key ends.
const EDGES: [(&str, &str); 7] = [
    ("§g", "ghp_"),
    ("§l", "glpat-"),
    ("§s", "sk-"),
    ("§i", "AKIA"),
    ("§B", concat!("-----BEGIN ", "PRIVATE KEY-----")),
    ("§E", concat!("-----END ", "PRIVATE KEY-----")),
    ("§/", "//"),
];

/// Filler, one for each mix of letters and digits a case needs.
const VALUES: [(&str, &str); 7] = [
    ("§c", "AAAAZZZZ"),
    ("§d", "AAAA1111"),
    ("§f", "AAAAAAAAAAAAZZZZ"),
    ("§m", "AAAAzzzz1111"),
    ("§w", "aaaazzzz"),
    ("§x", "AAAA1111AAAAzzzz"),
    ("§y", "AAAAzzzz11"),
];

/// `text` with every mark replaced by what it stands for.
pub(crate) fn made(text: &str) -> String {
    let marks = NAMES.iter().chain(&EDGES).chain(&VALUES);
    let made = marks.fold(text.to_owned(), |text, (mark, is)| text.replace(mark, is));
    assert!(!made.contains('§'), "an unknown mark in {text}");
    made
}

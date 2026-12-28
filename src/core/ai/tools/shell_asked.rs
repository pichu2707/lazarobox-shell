//! Whether the user asked, in what they typed this turn, for the package a
//! command adds or the files it deletes. Pure: the disk is the host's to
//! judge. Unsure is `None`, and the command asks.

use super::exec;

const ADD_WORDS: [&str; 5] = ["add", "install", "instala", "instalar", "añade"];
const ADD_MORE: [&str; 1] = ["agrega"];
const DELETE_WORDS: [&str; 7] = [
    "delete", "remove", "rm", "borra", "borrar", "elimina", "quita",
];
/// Any word ending in `n't` counts too.
const NEGATIONS: [&str; 7] = ["not", "dont", "never", "without", "no", "nunca", "sin"];

/// What a command does that the user asked for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wanted {
    /// The packages it adds, as written.
    Add(Vec<String>),
    /// The paths it deletes, as written, relative to its folder.
    Delete(Vec<String>),
}

/// What `command` does when it is one plain package addition or deletion and
/// every package or path of it was asked for in `typed`, the messages the user
/// typed in this turn: one sentence holds its exact text and an asking word
/// for that kind of action, and no sentence that holds it denies or asks.
/// A mention is still a guess at what was meant.
pub fn user_asked(command: &str, typed: &[String]) -> Option<Wanted> {
    let words: Vec<&str> = command.split(' ').collect();
    if !words.iter().all(|word| exec::is_plain_word(word)) {
        return None;
    }
    let (wanted, asking): (Wanted, &[&[&str]]) = match words.as_slice() {
        ["rm" | "rmdir", rest @ ..] => {
            let paths = paths(rest)?;
            (Wanted::Delete(paths), &[&DELETE_WORDS])
        }
        ["cargo" | "pnpm" | "yarn" | "bun", "add", rest @ ..]
        | ["npm", "install" | "i" | "add", rest @ ..] => (
            Wanted::Add(packages(rest, false)?),
            &[&ADD_WORDS, &ADD_MORE],
        ),
        ["go", "get", rest @ ..] => (Wanted::Add(packages(rest, true)?), &[&ADD_WORDS, &ADD_MORE]),
        _ => return None,
    };
    let (Wanted::Add(names) | Wanted::Delete(names)) = &wanted;
    let asked = |name: &String| {
        let mut found = false;
        for sentence in typed.iter().flat_map(|message| sentences(message)) {
            let tokens: Vec<&str> = sentence.split_whitespace().map(token).collect();
            if !tokens.contains(&name.as_str()) {
                continue;
            }
            let lower: Vec<String> = tokens.iter().map(|t| t.to_lowercase()).collect();
            let denied = lower.iter().any(|w| {
                NEGATIONS.contains(&w.as_str()) || w.ends_with("n't") || w.ends_with("n’t")
            });
            if denied || sentence.contains(['?', '¿']) {
                return false;
            }
            found |= (lower.iter()).any(|w| asking.iter().any(|set| set.contains(&w.as_str())));
        }
        found
    };
    names.iter().all(asked).then_some(wanted)
}

/// Names from a registry only: no flag, address, file or repository.
fn packages(specs: &[&str], go: bool) -> Option<Vec<String>> {
    let registry = |spec: &&str| {
        let scope = spec.strip_prefix('@');
        let (name, version) = match scope.unwrap_or(spec).split_once('@') {
            Some((name, version)) => (name, Some(version)),
            None => (scope.unwrap_or(spec), None),
        };
        // A `/` alone is a repository, except in a scope or a Go module.
        let slashes = name.matches('/').count();
        let plain = name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && (name.chars()).all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
            && (go || slashes == usize::from(scope.is_some()))
            && ![".tgz", ".tar", ".tar.gz"]
                .iter()
                .any(|end| name.ends_with(end));
        plain
            && version.is_none_or(|v| {
                !v.is_empty()
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
            })
    };
    (!specs.is_empty() && specs.iter().all(registry))
        .then(|| specs.iter().map(|spec| (*spec).to_owned()).collect())
}

/// Paths below the folder, each named one by one.
fn paths(args: &[&str]) -> Option<Vec<String>> {
    let flags = args.iter().take_while(|arg| arg.starts_with('-')).count();
    let (flags, paths) = args.split_at(flags);
    let known = |flag: &&str| matches!(*flag, "-r" | "-R" | "-f" | "-rf" | "-fr");
    let below = |path: &&str| {
        !path.starts_with(['/', '-', '~'])
            && !path.contains(['*', '?', '[', '{'])
            && (path.split('/')).all(|part| !matches!(part, "" | "." | ".."))
    };
    (flags.iter().all(known) && !paths.is_empty() && paths.iter().all(below))
        .then(|| paths.iter().map(|path| (*path).to_owned()).collect())
}

/// The sentences of a message. A dot inside a name ends none.
fn sentences(message: &str) -> impl Iterator<Item = &str> {
    let mut cut = Vec::new();
    let mut start = 0;
    let mut chars = message.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next_blank = chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if c == '\n' || c == ';' || matches!(c, '.' | '!' | '?') && next_blank {
            cut.push(&message[start..at + c.len_utf8()]);
            start = at + c.len_utf8();
        }
    }
    cut.push(&message[start..]);
    cut.into_iter()
}

/// A word without the quotes and punctuation around it. A leading dot is part
/// of a file's name.
fn token(word: &str) -> &str {
    word.trim_start_matches(['"', '\'', '`', '(', '¿', '¡'])
        .trim_end_matches(['"', '\'', '`', ')', '.', ',', ':', ';', '!', '?'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Vec<String> {
        vec![text.to_owned()]
    }

    fn adds(command: &str, text: &str) -> bool {
        matches!(user_asked(command, &typed(text)), Some(Wanted::Add(_)))
    }

    fn deletes(command: &str, text: &str) -> bool {
        matches!(user_asked(command, &typed(text)), Some(Wanted::Delete(_)))
    }

    #[test]
    fn an_asking_word_and_the_exact_name_in_one_sentence_allow_the_package() {
        for text in [
            "add lodash",
            "Please install lodash.",
            "instala lodash en el proyecto",
            "quiero instalar `lodash`",
            "Añade lodash",
            "agrega lodash, por favor",
            "The tests fail. Add lodash and run them.",
        ] {
            assert!(adds("npm install lodash", text), "{text}");
        }
        for command in [
            "cargo add serde",
            "pnpm add serde",
            "yarn add serde",
            "bun add serde",
            "npm i serde",
        ] {
            assert!(adds(command, "add serde"), "{command}");
        }
        assert!(adds("cargo add serde tokio", "add serde and tokio"));
        assert!(adds("npm install @types/node", "install @types/node"));
        assert!(adds("npm install lodash@4.17.0", "install lodash@4.17.0"));
        assert!(adds("go get github.com/a/b", "add github.com/a/b"));
    }

    #[test]
    fn a_mention_a_negation_or_a_question_asks() {
        for text in [
            "lodash is a library",
            "do not add lodash",
            "don't install lodash",
            "dont add lodash",
            "you shouldn't add lodash",
            "never add lodash",
            "do it without add lodash",
            "no instales nada, instala lodash no",
            "nunca instales lodash",
            "hazlo sin instalar lodash",
            "should we add lodash?",
            "¿añade lodash?",
            "I read about lodash. Add the tests.",
            "add lodash. Or rather not, never add lodash",
            "add lodash-es",
            "add lodashes",
            "remove lodash",
        ] {
            assert!(!adds("npm install lodash", text), "{text}");
        }
        assert!(!adds("npm install lodash", ""));
        assert_eq!(user_asked("npm install lodash", &[]), None);
    }

    #[test]
    fn another_version_source_flag_or_chain_asks() {
        for (command, text) in [
            ("npm install lodash@1.0.0", "add lodash"),
            ("cargo add serde tokio", "add serde"),
            ("npm install user/repo", "add user/repo"),
            ("npm install github:user/repo", "add github:user/repo"),
            ("npm install git+https://x/y", "add git+https://x/y"),
            ("npm install lodash@npm:evil", "add lodash@npm:evil"),
            ("npm install file:../x", "add file:../x"),
            ("npm install ./x", "add ./x"),
            ("npm install x.tgz", "add x.tgz"),
            ("cargo add serde --git https://x", "add serde"),
            ("npm install -g lodash", "add lodash"),
            ("npm install lodash && rm x", "add lodash, remove x"),
            ("npm install 'lodash'", "add lodash"),
            ("npm install", "add it"),
            ("npx lodash", "add lodash"),
            ("go get example.com/a@latest", "add example.com/a"),
        ] {
            assert_eq!(user_asked(command, &typed(text)), None, "{command}");
        }
    }

    #[test]
    fn a_deletion_names_every_path() {
        assert!(deletes("rm src/old.rs", "delete src/old.rs"));
        assert!(deletes("rm -f a.txt b.txt", "borra a.txt y b.txt"));
        assert!(deletes("rm -rf dist", "remove dist"));
        assert!(deletes("rm .env.local", "elimina .env.local"));
        assert!(deletes("rmdir out", "quita out"));
        assert!(deletes("rm a.txt", "rm a.txt"));
        for (command, text) in [
            ("rm src/old.rs", "delete old.rs"),
            ("rm a.txt b.txt", "delete a.txt"),
            ("rm a.txt", "do not delete a.txt"),
            ("rm a.txt", "no borres a.txt"),
            ("rm a.txt", "can you delete a.txt?"),
            ("rm a.txt", "add a.txt"),
            ("rm -rf .", "delete ."),
            ("rm -rf *", "delete *"),
            ("rm -rf src/", "delete src"),
            ("rm ../a", "delete ../a"),
            ("rm /etc/a", "delete /etc/a"),
            ("rm --no-preserve-root a", "delete a"),
            ("rm", "delete"),
            ("find . -delete", "delete ."),
        ] {
            assert_eq!(user_asked(command, &typed(text)), None, "{command}: {text}");
        }
    }

    #[test]
    fn every_message_of_the_turn_counts() {
        let typed = ["add serde".to_owned(), "also add tokio".to_owned()];
        assert!(user_asked("cargo add serde tokio", &typed).is_some());
    }
}

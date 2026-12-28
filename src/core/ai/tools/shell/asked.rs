//! Whether the user asked, in what they typed this turn, for the package a
//! command adds or the files it deletes. Only a whole sentence of one closed
//! form counts, so that a longer request that mentions a name allows nothing.
//! Pure: the disk has its say in [`Asked::clear`]. Unsure is no.

use super::permit::{DiskChecks, Permit, YOU_ASKED};
use crate::core::ai::tools::allow::Program;
use crate::core::ai::tools::exec;

const ADD_WORDS: [&str; 6] = [
    "add",
    "install",
    "instala",
    "instalar",
    "a\u{f1}ade",
    "agrega",
];
const DELETE_WORDS: [&str; 7] = [
    "delete", "remove", "rm", "borra", "borrar", "elimina", "quita",
];
const MANAGERS: [&str; 6] = ["cargo", "npm", "pnpm", "yarn", "bun", "go"];
/// Anything quoted or shown as code may be someone else's words.
const QUOTES: [char; 9] = [
    '"', '\'', '`', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{ab}', '\u{bb}',
];

#[derive(Clone, PartialEq, Eq, Debug)]
enum Wanted {
    /// The manager, its arguments and the packages among them, as written.
    Add(Program, Vec<String>, Vec<String>),
    /// The paths as the command names them, from its folder.
    Delete(Vec<String>),
}

/// A plain package addition or deletion whose every name the user asked for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Asked {
    command: String,
    wanted: Wanted,
    /// Every sentence that asked named the manager too.
    named: bool,
}

impl Asked {
    pub fn clear(self, disk: &impl DiskChecks) -> Option<Permit> {
        let clear = match &self.wanted {
            Wanted::Add(program, args, _) => {
                (self.named || disk.only_manager(program.name()))
                    && disk.model_edits()
                    && disk.script_bodies(*program, args)
            }
            Wanted::Delete(paths) => disk.deletions(paths),
        };
        (clear && disk.untainted() && disk.cwd()).then(|| Permit::unasked(self.command, YOU_ASKED))
    }
}

/// What `command`, run in `cwd` (from the project's root, empty for the root),
/// does when it is one plain package addition or deletion and every package or
/// path of it is in a sentence of `typed`, the messages the user typed in this
/// turn, that asks for exactly that.
pub fn user_asked(command: &str, cwd: &str, typed: &[String]) -> Option<Asked> {
    let words: Vec<&str> = command.split(' ').collect();
    if !words.iter().all(|word| exec::is_plain_word(word)) {
        return None;
    }
    let wanted = match words.as_slice() {
        ["rm" | "rmdir", rest @ ..] => Wanted::Delete(paths(rest)?),
        [
            manager @ ("cargo" | "pnpm" | "yarn" | "bun"),
            "add",
            rest @ ..,
        ] => added(manager, "add", rest)?,
        ["npm", verb @ ("install" | "i" | "add"), rest @ ..] => added("npm", verb, rest)?,
        ["go", "get", rest @ ..] => added("go", "get", rest)?,
        _ => return None,
    };
    let (deletes, manager, names): (bool, &str, Vec<String>) = match &wanted {
        Wanted::Add(program, _, names) => (false, program.name(), names.clone()),
        Wanted::Delete(paths) => {
            let from_root = |path: &String| match cwd {
                "" | "." => path.clone(),
                cwd => format!("{cwd}/{path}"),
            };
            (true, "", paths.iter().map(from_root).collect())
        }
    };
    let asked: Vec<Sentence> = (typed.iter())
        .flat_map(|message| sentences(message))
        .filter_map(|sentence| parse(&sentence))
        .filter(|sentence| sentence.deletes == deletes)
        .filter(|sentence| deletes || sentence.manager.is_none_or(|m| m == manager))
        .collect();
    let mut named = true;
    for name in &names {
        let holding: Vec<&Sentence> = (asked.iter())
            .filter(|sentence| sentence.names.contains(name))
            .collect();
        if holding.is_empty() {
            return None;
        }
        named &= holding.iter().any(|sentence| sentence.manager.is_some());
    }
    Some(Asked {
        command: command.to_owned(),
        wanted,
        named,
    })
}

fn added(manager: &str, verb: &str, specs: &[&str]) -> Option<Wanted> {
    let program = Program::parse(manager)?;
    let names = packages(specs, program == Program::Go)?;
    let args = std::iter::once(verb.to_owned()).chain(names.iter().cloned());
    Some(Wanted::Add(program, args.collect(), names))
}

/// One sentence of the closed form.
struct Sentence {
    deletes: bool,
    names: Vec<String>,
    manager: Option<&'static str>,
}

/// `verb name[, name and name] [with manager]`, with `please` or `por favor`
/// before or after, and nothing else.
fn parse(sentence: &str) -> Option<Sentence> {
    let mut words: Vec<String> = Vec::new();
    for word in sentence.trim_end_matches(['.', '!']).split_whitespace() {
        match word.strip_suffix(',') {
            Some(word) => words.extend([word, ","].map(str::to_owned)),
            None => words.push(word.to_owned()),
        }
    }
    words.retain(|word| !word.is_empty());
    let mut words: &[String] = &words;
    let is = |word: Option<&String>, text: &str| word.is_some_and(|w| w.to_lowercase() == text);
    let polite = [&["please"][..], &["por", "favor"]];
    for please in polite {
        let n = please.len();
        if words.len() > n && please.iter().zip(words).all(|(p, w)| is(Some(w), p)) {
            words = &words[n..];
            words = words.strip_prefix(&[",".to_owned()]).unwrap_or(words);
        }
        if words.len() > n
            && please
                .iter()
                .zip(&words[words.len() - n..])
                .all(|(p, w)| is(Some(w), p))
        {
            words = &words[..words.len() - n];
            words = words.strip_suffix(&[",".to_owned()]).unwrap_or(words);
        }
    }
    let (verb, mut rest) = words.split_first()?;
    let verb = verb.to_lowercase();
    let deletes = DELETE_WORDS.contains(&verb.as_str());
    if !deletes && !ADD_WORDS.contains(&verb.as_str()) {
        return None;
    }
    let mut manager = None;
    if let [head @ .., with, name] = rest
        && matches!(with.to_lowercase().as_str(), "with" | "con")
    {
        manager = Some(*MANAGERS.iter().find(|m| is(Some(name), m))?);
        rest = head;
    }
    let mut names = Vec::new();
    let mut wants_name = true;
    for word in rest {
        let joins = matches!(word.as_str(), "," | "and" | "y");
        match (wants_name, joins) {
            (true, false) => names.push(word.clone()),
            (false, true) => {}
            // `a, and b`.
            (true, true) if word != "," && !names.is_empty() => continue,
            _ => return None,
        }
        wants_name = joins;
    }
    (!wants_name).then_some(Sentence {
        deletes,
        names,
        manager,
    })
}

/// The sentences of a message that holds nothing quoted. A line break ends
/// none, so a wrapped `do not` keeps its sentence whole.
fn sentences(message: &str) -> Vec<String> {
    let quoted = message.contains(QUOTES)
        || message
            .lines()
            .any(|line| line.trim_start().starts_with('>'));
    if quoted {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut sentence = Vec::new();
    for word in message.split_whitespace() {
        sentence.push(word);
        if word.ends_with(['.', '!', '?']) {
            out.push(sentence.join(" "));
            sentence.clear();
        }
    }
    out.push(sentence.join(" "));
    out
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

#[cfg(test)]
mod tests {
    use super::super::{ReadTarget, Verb};
    use super::*;

    /// The answer of the disk: a project with `manager` alone, in which every
    /// check passes.
    struct Project(&'static str);

    impl DiskChecks for Project {
        fn cwd(&self) -> bool {
            true
        }
        fn links(&self, _: &[ReadTarget]) -> bool {
            true
        }
        fn walk(&self, _: &[ReadTarget]) -> bool {
            true
        }
        fn git_config(&self, _: Verb) -> bool {
            true
        }
        fn script_bodies(&self, _: Program, _: &[String]) -> bool {
            true
        }
        fn model_edits(&self) -> bool {
            true
        }
        fn untainted(&self) -> bool {
            true
        }
        fn only_manager(&self, manager: &str) -> bool {
            manager == self.0
        }
        fn deletions(&self, _: &[String]) -> bool {
            true
        }
    }

    fn goes(command: &str, cwd: &str, text: &str, only: &'static str) -> bool {
        user_asked(command, cwd, &[text.to_owned()])
            .and_then(|asked| asked.clear(&Project(only)))
            .is_some()
    }

    #[test]
    fn a_whole_sentence_of_the_closed_form_allows_the_package() {
        for text in [
            "add lodash",
            "Add lodash.",
            "please install lodash",
            "install lodash, please",
            "instala lodash por favor",
            "por favor, instalar lodash",
            "Añade lodash",
            "agrega lodash",
            "add lodash with npm",
            "instala lodash con npm!",
            "The tests fail. Add lodash.",
        ] {
            assert!(goes("npm install lodash", "", text, "npm"), "{text}");
        }
        assert!(goes(
            "cargo add serde tokio",
            "",
            "add serde and tokio",
            "cargo"
        ));
        assert!(goes(
            "cargo add serde tokio clap",
            "",
            "add serde, tokio y clap",
            "cargo"
        ));
        assert!(goes("npm i @types/node", "", "install @types/node", "npm"));
        assert!(goes(
            "npm install lodash@4.1.0",
            "",
            "add lodash@4.1.0",
            "npm"
        ));
        assert!(goes(
            "go get github.com/a/b",
            "",
            "add github.com/a/b",
            "go"
        ));
    }

    // What the security review got through with no prompt, in both languages.
    #[test]
    fn a_mention_inside_a_longer_request_allows_nothing() {
        for (command, text) in [
            (
                "rm src/main.rs",
                "remove the unused imports from src/main.rs",
            ),
            (
                "rm src/main.rs",
                "quita los imports sin usar de src/main.rs",
            ),
            ("rm src/a.rs", "borra la l\u{ed}nea 3 de src/a.rs"),
            ("rm src/a.rs", "delete line 3 of src/a.rs"),
            ("rm .gitignore", "remove dist from .gitignore"),
            ("rm .gitignore", "quita dist de .gitignore"),
            ("npm install button", "add a button to the page"),
            (
                "npm install button",
                "a\u{f1}ade un button a la p\u{e1}gina",
            ),
            ("npm install lodash", "add ramda instead of lodash"),
            ("npm install lodash", "a\u{f1}ade ramda en vez de lodash"),
            ("npm install lodash", "do not add lodash"),
            ("npm install lodash", "no instales lodash"),
            ("npm install lodash", "add lodash?"),
            ("npm install lodash", "\u{bf}a\u{f1}ade lodash?"),
            ("npm install lodash", "the README says \"add lodash\""),
            ("npm install lodash", "\"it fails. add lodash. then\""),
            ("npm install lodash", "el error dice 'instala lodash'"),
            ("npm install lodash", "run `add lodash`"),
            ("npm install lodash", "```\nadd lodash\n```"),
            ("npm install lodash", "> add lodash"),
            ("rm dist", "> they wrote:\ndelete dist"),
            ("rm dist", "do not\ndelete dist"),
            ("rm dist", "no\nborres dist. never; delete dist"),
            ("npm install lodash", "add lodash with pnpm"),
            ("npm install lodash", "add lodash and then run the tests"),
            ("npm install lodash", "add lodash-es"),
            ("npm install lodash", "remove lodash"),
        ] {
            assert!(!goes(command, "", text, "npm"), "{command}: {text}");
        }
    }

    #[test]
    fn the_manager_is_named_or_is_the_projects_only_one() {
        assert!(!goes("npm install serde", "", "add serde", "cargo"));
        assert!(!goes(
            "npm install serde",
            "",
            "add serde with cargo",
            "npm"
        ));
        assert!(goes("npm install serde", "", "add serde with npm", "cargo"));
    }

    #[test]
    fn a_path_is_compared_from_the_root_of_the_project() {
        assert!(!goes("rm build", "sub", "delete build", ""));
        assert!(goes("rm build", "sub", "delete sub/build", ""));
        assert!(goes("rm -f a.txt b.txt", "", "borra a.txt y b.txt", ""));
        assert!(goes("rm -rf dist", "", "remove dist", ""));
        assert!(goes("rm .env.local", "", "elimina .env.local", ""));
        assert!(goes("rmdir out", "", "quita out", ""));
        assert!(!goes("rm a.txt b.txt", "", "delete a.txt", ""));
    }

    #[test]
    fn another_version_source_flag_or_chain_is_never_asked_for() {
        for (command, text) in [
            ("npm install lodash@1.0.0", "add lodash"),
            ("npm install user/repo", "add user/repo"),
            ("npm install github:user/repo", "add github:user/repo"),
            ("npm install git+https://x/y", "add git+https://x/y"),
            ("npm install lodash@npm:evil", "add lodash@npm:evil"),
            ("npm install file:../x", "add file:../x"),
            ("npm install x.tgz", "add x.tgz"),
            ("npm install -g lodash", "add lodash"),
            ("npm install lodash && rm x", "add lodash"),
            ("npm install", "add it"),
            ("npx lodash", "add lodash"),
            ("rm -rf .", "delete ."),
            ("rm -rf src/", "delete src/"),
            ("rm ../a", "delete ../a"),
            ("rm /etc/a", "delete /etc/a"),
            ("rm --no-preserve-root a", "delete a"),
            ("find . -delete", "delete ."),
        ] {
            assert!(!goes(command, "", text, "npm"), "{command}: {text}");
        }
    }
}

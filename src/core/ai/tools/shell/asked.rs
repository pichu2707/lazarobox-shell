//! Whether the user asked, in what they typed this turn, for the package a
//! command adds or the files it deletes. Only a whole message of closed-form
//! sentences counts, so that a longer request that mentions a name, or takes
//! it back, allows nothing.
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
    /// The manager and its arguments: the verb, then the packages.
    Add(Program, Vec<String>),
    /// The paths as the command names them, from its folder, each with
    /// whether the user spoke of it as a folder.
    Delete(Vec<(String, bool)>),
}

/// A plain package addition or deletion whose every name the user asked for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Asked {
    command: String,
    wanted: Wanted,
}

impl Asked {
    pub fn clear(self, disk: &impl DiskChecks) -> Option<Permit> {
        let clear = match &self.wanted {
            Wanted::Add(program, args) => {
                disk.model_edits(*program) && disk.script_bodies(*program, args)
            }
            Wanted::Delete(paths) => disk.deletions(paths),
        };
        (clear && disk.untainted() && disk.cwd()).then(|| Permit::unasked(self.command, YOU_ASKED))
    }
}

/// What `command`, run in `cwd` (from the project's root, empty for the root),
/// does when it is one plain package addition or deletion and `typed`, the
/// messages the user typed in this turn, ask for exactly that and hold nothing
/// else. A package also needs its manager named, or the command typed whole.
pub fn user_asked(command: &str, cwd: &str, typed: &[String]) -> Option<Asked> {
    let words: Vec<&str> = command.split(' ').collect();
    if !words.iter().all(|word| exec::is_plain_word(word)) {
        return None;
    }
    let mut wanted = match words.as_slice() {
        ["rm" | "rmdir", rest @ ..] => {
            Wanted::Delete(paths(rest)?.into_iter().map(|path| (path, false)).collect())
        }
        [
            manager @ ("cargo" | "pnpm" | "yarn" | "bun"),
            "add",
            rest @ ..,
        ] => added(manager, "add", rest)?,
        ["npm", verb @ ("install" | "i" | "add"), rest @ ..] => added("npm", verb, rest)?,
        ["go", "get", rest @ ..] => added("go", "get", rest)?,
        _ => return None,
    };
    let at_root = matches!(cwd, "" | ".");
    // From another folder the same words would add to another package.
    if !at_root && matches!(wanted, Wanted::Add(..)) {
        return None;
    }
    let mut whole = false;
    let mut sentences_typed = Vec::new();
    for message in typed {
        let message = message.trim();
        // From another folder the same words would name other files.
        if at_root && message.strip_suffix(['.', '!']).unwrap_or(message) == command {
            whole = true;
            continue;
        }
        if message.contains(QUOTES) || message.contains(['?', '>']) {
            return None;
        }
        for sentence in sentences(message) {
            sentences_typed.push(parse(&sentence)?);
        }
    }
    let (deletes, manager) = match &wanted {
        Wanted::Add(program, _) => (false, Some(program.name())),
        Wanted::Delete(_) => (true, None),
    };
    // A sentence of another kind may take back what one before it asked.
    let contrary = |sentence: &Sentence| {
        sentence.deletes != deletes || sentence.manager.is_some_and(|m| Some(m) != manager)
    };
    if sentences_typed.iter().any(contrary) || (!whole && sentences_typed.is_empty()) {
        return None;
    }
    let asked = |name: &str| {
        (sentences_typed.iter())
            .filter(|sentence| sentence.manager == manager)
            .flat_map(|sentence| &sentence.names)
            .filter(|(said, _)| said == name)
            .map(|(_, folder)| *folder)
            .reduce(|a, b| a || b)
    };
    match &mut wanted {
        Wanted::Add(_, args) => {
            if !whole && args[1..].iter().any(|name| asked(name).is_none()) {
                return None;
            }
        }
        Wanted::Delete(paths) => {
            for (path, folder) in paths {
                let from_root = match cwd {
                    "" | "." => path.clone(),
                    cwd => format!("{cwd}/{path}"),
                };
                // The user's own command says what it removes.
                *folder = if whole { true } else { asked(&from_root)? };
            }
        }
    }
    Some(Asked {
        command: command.to_owned(),
        wanted,
    })
}

fn added(manager: &str, verb: &str, specs: &[&str]) -> Option<Wanted> {
    let program = Program::parse(manager)?;
    let names = packages(specs, program == Program::Go)?;
    let args = std::iter::once(verb.to_owned()).chain(names.iter().cloned());
    Some(Wanted::Add(program, args.collect()))
}

/// One sentence of the closed form.
struct Sentence {
    deletes: bool,
    /// Each name, with whether it was spoken of as a folder.
    names: Vec<(String, bool)>,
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
    let mut names: Vec<(String, bool)> = Vec::new();
    let mut wants_name = true;
    // `the` may only lead to `folder`.
    let (mut article, mut folder) = (false, false);
    for word in rest {
        let joins = matches!(word.as_str(), "," | "and" | "y");
        let lower = word.to_lowercase();
        match (wants_name, joins) {
            (true, false) if !article && !folder && matches!(lower.as_str(), "the" | "la") => {
                article = true;
                continue;
            }
            (true, false) if !folder && matches!(lower.as_str(), "folder" | "carpeta") => {
                folder = true;
                continue;
            }
            (true, false) if !article || folder => {
                let name = word.strip_suffix('/');
                folder |= name.is_some();
                names.push((name.unwrap_or(word).to_owned(), folder));
                (article, folder) = (false, false);
            }
            (false, true) => {}
            // `a, and b`.
            (true, true) if word != "," && !names.is_empty() && !article && !folder => continue,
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

/// The sentences of a message. A line break ends none, so a wrapped `do not`
/// keeps its sentence whole.
fn sentences(message: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut sentence = Vec::new();
    for word in message.split_whitespace() {
        sentence.push(word);
        if word.ends_with(['.', '!']) {
            out.push(sentence.join(" "));
            sentence.clear();
        }
    }
    if !sentence.is_empty() {
        out.push(sentence.join(" "));
    }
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

    /// The answer of the disk: every check passes.
    struct Project;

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
        fn model_edits(&self, _: Program) -> bool {
            true
        }
        fn untainted(&self) -> bool {
            true
        }
        fn refs(&self, _: &[String]) -> bool {
            true
        }
        fn history(&self) -> bool {
            true
        }
        fn deletions(&self, _: &[(String, bool)]) -> bool {
            true
        }
    }

    fn goes(command: &str, cwd: &str, typed: &[&str]) -> bool {
        let typed: Vec<String> = typed.iter().map(|text| (*text).to_owned()).collect();
        user_asked(command, cwd, &typed)
            .and_then(|asked| asked.clear(&Project))
            .is_some()
    }

    #[test]
    fn a_whole_message_of_the_closed_form_allows_the_package() {
        for text in [
            "add lodash with npm",
            "Add lodash with npm.",
            "please install lodash with npm",
            "install lodash with npm, please",
            "instala lodash con npm por favor",
            "por favor, instalar lodash con npm",
            "A\u{f1}ade lodash con npm!",
            "agrega lodash con npm",
            "npm install lodash",
            "npm install lodash.",
        ] {
            assert!(goes("npm install lodash", "", &[text]), "{text}");
        }
        let serde = "cargo add serde tokio clap";
        assert!(goes(serde, "", &["add serde, tokio y clap with cargo"]));
        assert!(goes(serde, "", &[serde]));
        assert!(goes(
            "npm i @types/node",
            "",
            &["install @types/node with npm"]
        ));
        assert!(goes(
            "go get github.com/a/b",
            "",
            &["add github.com/a/b with go"]
        ));
    }

    // "install dependencies" or "add it" must not fetch a package of that name.
    #[test]
    fn a_package_needs_its_manager_or_the_whole_command() {
        for (command, text) in [
            ("npm install dependencies", "install dependencies"),
            ("npm install tests", "add tests"),
            ("npm install it", "add it"),
            ("npm install todo", "instala todo"),
            ("npm install lodash", "add lodash"),
            ("npm install lodash", "add lodash with pnpm"),
            ("npm install lodash", "npm i lodash"),
            ("npm install lodash", "npm install lodash lodash-es"),
        ] {
            assert!(!goes(command, "", &[text]), "{command}: {text}");
        }
    }

    // What the security reviews got through with no prompt, in both languages.
    #[test]
    fn anything_else_in_the_message_allows_nothing() {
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
            ("rm .gitignore", "remove dist from .gitignore"),
            ("npm install button", "add a button to the page with npm"),
            ("npm install lodash", "add ramda instead of lodash with npm"),
            ("npm install lodash", "do not add lodash with npm"),
            ("npm install lodash", "add lodash with npm?"),
            (
                "npm install lodash",
                "the README says \"add lodash with npm\"",
            ),
            ("npm install lodash", "run `npm install lodash`"),
            ("npm install lodash", "```\nnpm install lodash\n```"),
            ("npm install lodash", "> add lodash with npm"),
            (
                "npm install lodash",
                "add lodash with npm. Wait, no, do not add lodash",
            ),
            (
                "npm install lodash",
                "a\u{f1}ade lodash con npm. No, no lo a\u{f1}adas",
            ),
            ("npm install lodash", "add lodash with npm. remove lodash"),
            ("npm install lodash", "The tests fail. Add lodash with npm."),
            ("rm a.txt", "delete a.txt. No, keep a.txt"),
            ("rm a.txt", "borra a.txt. No, deja a.txt"),
            ("rm a.txt", "do not\ndelete a.txt"),
            ("rm a.txt", "delete a.txt. Really?"),
        ] {
            assert!(!goes(command, "", &[text]), "{command}: {text}");
        }
        assert!(!goes("rm a.txt", "", &["delete a.txt", "no, keep it"]));
        assert!(goes(
            "rm a.txt b.txt",
            "",
            &["delete a.txt", "delete b.txt."]
        ));
    }

    #[test]
    fn a_path_is_compared_from_the_root_of_the_project() {
        assert!(!goes("rm build", "sub", &["delete build"]));
        assert!(goes("rm build", "sub", &["delete sub/build"]));
        assert!(goes("rm -f a.txt b.txt", "", &["borra a.txt y b.txt"]));
        assert!(goes("rm .env.local", "", &["elimina .env.local"]));
        assert!(goes("rmdir out", "", &["quita out/"]));
        assert!(!goes("rm a.txt b.txt", "", &["delete a.txt"]));
    }

    // From another folder the same words name other files.
    #[test]
    fn a_command_typed_whole_counts_at_the_root_only() {
        for (cwd, typed) in [("sub", "rm a.txt"), ("sub", "npm install lodash")] {
            assert!(!goes(typed, cwd, &[typed]), "{typed}");
        }
        for cwd in ["", "."] {
            assert!(goes("rm a.txt", cwd, &["rm a.txt"]));
        }
    }

    // From another folder a sentence would add to another package.
    #[test]
    fn a_sentence_adds_a_package_at_the_root_only() {
        let typed = ["add lodash with npm"];
        assert!(!goes("npm install lodash", "sub", &typed));
        assert!(goes("npm install lodash", "", &typed));
    }

    // Whether the user spoke of a folder goes to the disk with each path.
    #[test]
    fn a_folder_is_told_apart_from_a_file() {
        let wanted = |text: &str| {
            let asked = user_asked("rm -rf react", "", &[text.to_owned()]).unwrap();
            let Wanted::Delete(paths) = asked.wanted else {
                panic!("a deletion")
            };
            paths
        };
        for text in [
            "delete react/",
            "delete folder react",
            "delete the folder react",
            "borra la carpeta react",
            "borra carpeta react",
        ] {
            assert_eq!(wanted(text), [("react".to_owned(), true)], "{text}");
        }
        assert_eq!(wanted("remove react"), [("react".to_owned(), false)]);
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
            assert!(!goes(command, "", &[text]), "{command}: {text}");
        }
    }
}

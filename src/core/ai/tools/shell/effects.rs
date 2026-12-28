//! What a command may do that the question to the user should name. It reads
//! words, not meaning: a script, a variable or `eval` hides anything from it,
//! and no list of names is complete. So a mark only words the question, and no
//! mark is no proof of anything.

use super::lex::base_name;

/// The reasons to ask that a command's words give.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Effects {
    /// It may add a package that the project does not declare.
    pub adds_package: bool,
    pub deletes: bool,
    /// It may push, publish, upload or deploy.
    pub publishes: bool,
    /// It may bring text from GitHub.
    pub reads_github: bool,
    /// It starts something that may reach the network by itself: after it,
    /// nothing of the turn that runs code goes unasked.
    pub network: bool,
}

/// Programs that install packages by a verb.
const MANAGERS: [&str; 17] = [
    "npm", "pnpm", "yarn", "bun", "cargo", "pip", "pip3", "uv", "go", "poetry", "gem", "brew",
    "apt", "apt-get", "dnf", "pacman", "composer",
];
/// Programs and verbs that fetch a package to run it.
const FETCHERS: [&str; 6] = ["npx", "bunx", "pnpx", "uvx", "pipx", "dlx"];
const DELETERS: [&str; 4] = ["rm", "rmdir", "unlink", "shred"];
const PUBLISHERS: [&str; 5] = ["push", "publish", "upload", "deploy", "send-pack"];
/// git's verbs that bring what others wrote.
const GIT_NETWORK: [&str; 5] = ["fetch", "pull", "clone", "ls-remote", "submodule"];
/// Programs that fetch, and interpreters and runners, which may. No list of
/// these closes it; a program named by a path counts too.
const NETWORK: [&str; 27] = [
    "curl", "wget", "aria2c", "gh", "ssh", "scp", "rsync", "nc", "python", "node", "nodejs",
    "ruby", "perl", "php", "deno", "bun", "bash", "sh", "zsh", "make", "just", "xargs", "eval",
    "source", "docker", "podman", ".",
];
/// A manager's verb that asks its registry and installs nothing.
const REGISTRY_READS: [(&str, &str); 4] = [
    ("npm", "view"),
    ("pnpm", "view"),
    ("yarn", "info"),
    ("cargo", "info"),
];

/// The effects of the simple commands of a line. A quoted word is split
/// again, so what `sh -c '...'` runs is seen.
pub(super) fn of(commands: &[Vec<String>]) -> Effects {
    let mut effects = Effects::default();
    for command in commands {
        let words: Vec<&str> = command
            .iter()
            .flat_map(|word| word.split(|c: char| c.is_whitespace() || ";&|()<>`$\"'".contains(c)))
            .filter(|word| !word.is_empty())
            .collect();
        let has = |name: &str| words.iter().any(|w| base_name(w) == name);
        effects.adds_package |= adds_package(&words);
        effects.deletes |= words
            .iter()
            .any(|w| DELETERS.contains(&base_name(w)) || matches!(*w, "-delete" | "--delete"))
            || has("git") && (has("rm") || has("clean"))
            || has("cargo") && has("clean");
        effects.publishes |=
            words.iter().any(|w| PUBLISHERS.contains(w)) || has("gh") || has("twine");
        let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
        let named = |name: &str| lower.iter().any(|w| base_name(w) == name);
        let git_network = named("git")
            && (GIT_NETWORK.iter().any(|verb| named(verb))
                || named("remote") && named("update")
                || named("archive") && lower.iter().any(|w| w.starts_with("--remote")));
        effects.reads_github |= named("gh")
            || git_network
            || lower
                .iter()
                .any(|w| w.contains("github.com") || w.contains("githubusercontent.com"));
        effects.network |= git_network
            || NETWORK.iter().any(|name| named(name))
            || FETCHERS.iter().any(|name| named(name))
            || lower
                .iter()
                .any(|w| versioned_python(base_name(w)) || w.contains("/dev/tcp"))
            || REGISTRY_READS
                .iter()
                .any(|(manager, verb)| named(manager) && named(verb))
            || command.first().is_some_and(|program| program.contains('/'));
    }
    effects
}

/// `python3`, `python3.11` and their like.
fn versioned_python(name: &str) -> bool {
    name.strip_prefix("python")
        .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

fn adds_package(words: &[&str]) -> bool {
    if words.iter().any(|w| FETCHERS.contains(&base_name(w))) {
        return true;
    }
    let Some(manager) = words.iter().position(|w| MANAGERS.contains(&base_name(w))) else {
        return false;
    };
    // `go run pkg@version` fetches what the module does not declare.
    if base_name(words[manager]) == "go" && words.iter().any(|w| w.contains('@')) {
        return true;
    }
    let mut rest = words[manager + 1..].iter();
    while let Some(&word) = rest.next() {
        match word {
            "add" | "get" | "require" => return true,
            // Alone, or with flags only, it installs what is declared.
            "install" | "i" => return rest.any(|w| !w.starts_with('-')),
            _ => {}
        }
    }
    false
}

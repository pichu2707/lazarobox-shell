//! The ask of a remote git tool (#973): what the user reads before `git_fetch`
//! (`git_pull`, `git_push`) reaches `origin` with their credentials.
//! Pure: the host fills it from the repo and the network step, this only
//! decides what the question says. Nothing in it comes from the remote.

use crate::core::ai::{
    orchestra::WorkerKey,
    tools::git::remote::{RemoteOp, notice::shown, url::RemoteUrl},
};

/// The facts of one remote ask. Every text field is one clean line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RemoteAsk {
    pub op: RemoteOp,
    /// The effective URL the network step will use, whole: scheme, user, host
    /// and path (the user must read where their credentials go).
    pub url: String,
    /// The host (and port), shown first.
    pub host: String,
    pub branch: String,
    /// Local `refs/remotes/origin/<b>`, `None` for a branch not seen yet.
    pub old: Option<String>,
    /// Push: the pinned sha. Pull: HEAD at ask time.
    pub head: Option<String>,
    /// Push: the outgoing subjects, at most 10.
    pub commits: Vec<String>,
    pub more: usize,
    /// Push: every outgoing commit, full shas sorted (what the push is checked
    /// against after the `y`; the question shows only the newest 10).
    pub outgoing: Vec<String>,
    /// The origin URL is not the one the user approved last time in this
    /// session (a worker may have rewritten it).
    pub changed: bool,
    /// Facts the host found that the user must read before answering, one
    /// clean line each (the first use of the store, an ssh config that is
    /// not used).
    pub notes: Vec<String>,
    pub worker: Option<(WorkerKey, String)>,
}

impl RemoteAsk {
    /// The ask of `op` on `branch` of `url`, or `None` when the URL or the
    /// branch would not be shown whole (a secret redacted, a cut): `y` must
    /// approve exactly what is read, so the host refuses with a notice.
    pub fn new(op: RemoteOp, url: &RemoteUrl, branch: &str) -> Option<Self> {
        let whole = |text: &str| (shown(text) == text).then(|| text.to_owned());
        Some(Self {
            op,
            url: whole(url.as_str())?,
            host: whole(&url.host())?,
            branch: whole(branch)?,
            old: None,
            head: None,
            commits: Vec::new(),
            more: 0,
            outgoing: Vec::new(),
            changed: false,
            notes: Vec::new(),
            worker: None,
        })
    }

    /// The first line: what happens, to which branch, and the host first.
    pub fn target(&self) -> String {
        if self.op == RemoteOp::Push {
            return self.push_target();
        }
        let (verb, to, tail) = match self.op {
            RemoteOp::Fetch => (
                "fetch",
                "from",
                "your credentials are used; the working tree is not touched",
            ),
            RemoteOp::Pull => (
                "pull",
                "from",
                "your credentials are used; fast-forward only",
            ),
            RemoteOp::Push => ("push", "to", "your credentials are used; nothing is forced"),
        };
        format!("{verb} origin/{} {to} {} ({tail})", self.branch, self.host)
    }

    /// The first line of a push: the commit, the host first, the count and
    /// what it is counted against (a worker can rewrite the local ref).
    fn push_target(&self) -> String {
        let branch = &self.branch;
        let sha = self
            .head
            .as_deref()
            .and_then(|h| h.get(..7))
            .unwrap_or("HEAD");
        let total = self.commits.len() + self.more;
        let count = if total == 1 {
            "1 commit".to_owned()
        } else {
            format!("{total} commits")
        };
        let against = match self.old {
            Some(_) => format!("counted against the local origin/{branch}"),
            None => "counted against the local origin refs".to_owned(),
        };
        format!(
            "push {sha} to {}: origin/{branch} ({count}; {against}; your credentials are used; nothing is forced)",
            self.host
        )
    }

    /// The second line: the whole URL.
    pub fn command(&self) -> String {
        self.url.clone()
    }

    /// The fact the user must see before answering, if any.
    pub fn notice(&self) -> Option<String> {
        let changed = self.changed.then(|| {
            "origin URL changed since you last approved it: read the URL before you answer"
                .to_owned()
        });
        let outgoing =
            (!self.commits.is_empty()).then(|| "commits to send, newest first:".to_owned());
        let more = (self.more > 0).then(|| format!("and {} more", self.more));
        let lines: Vec<String> = changed
            .into_iter()
            .chain(self.notes.clone())
            .chain(outgoing)
            .chain(self.commits.iter().map(|subject| format!("  {subject}")))
            .chain(more)
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::git::remote::url::check_url;

    fn ask(url: &str, branch: &str) -> RemoteAsk {
        RemoteAsk::new(RemoteOp::Fetch, &check_url(url).unwrap(), branch).unwrap()
    }

    // Spec (git-remote, Ask every time; Remote URL policy): the host comes
    // first, the URL is shown whole on its own line, and the question is one
    // line plus the URL.
    #[test]
    fn ask_shows_host_first_redacted_one_line() {
        let a = ask("https://example.com/o/r.git", "feat/x");
        let target = a.target();
        assert!(
            target.starts_with("fetch origin/feat/x from example.com"),
            "{target}"
        );
        assert!(!target.contains('\n'));
        assert_eq!(a.command(), "https://example.com/o/r.git");
        // The scp form keeps its user: the user reads who connects.
        let scp = ask("git@example.com:o/r.git", "main");
        assert_eq!(scp.command(), "git@example.com:o/r.git");
        assert_eq!(scp.host, "example.com");
        // A port is part of the host, shown first.
        let port = ask("ssh://git@example.com:2222/o/r.git", "main");
        assert!(
            port.target().contains("from example.com:2222"),
            "{}",
            port.target()
        );
    }

    // The ask cannot hide anything: a URL that a secret filter would change,
    // or a branch that would be cut, is not asked.
    #[test]
    fn a_url_or_branch_that_would_not_show_whole_is_not_asked() {
        let url = check_url("https://example.com/o/r.git").unwrap();
        let long = "b".repeat(200);
        assert!(RemoteAsk::new(RemoteOp::Fetch, &url, &long).is_none());
        let token = check_url("https://example.com/ghp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA/r.git");
        if let Ok(token) = token {
            assert!(RemoteAsk::new(RemoteOp::Fetch, &token, "main").is_none());
        }
        assert!(RemoteAsk::new(RemoteOp::Fetch, &url, "main").is_some());
    }

    // #1058: a URL or branch with an invisible character is not asked.
    #[test]
    fn a_branch_with_an_invisible_character_is_not_asked() {
        let url = check_url("https://example.com/o/r.git").unwrap();
        for c in [
            '\u{fe00}',
            '\u{fe0f}',
            '\u{e0100}',
            '\u{180e}',
            '\u{034f}',
            '\u{115f}',
            '\u{1160}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{fffb}',
            '\u{2800}',
        ] {
            let branch = format!("fe{c}at");
            assert!(
                RemoteAsk::new(RemoteOp::Fetch, &url, &branch).is_none(),
                "U+{:04X}",
                c as u32
            );
        }
    }

    #[test]
    fn a_url_with_an_invisible_character_is_not_asked() {
        for c in ['\u{fe0f}', '\u{e0100}', '\u{3164}', '\u{2800}', '\u{034f}'] {
            let raw = format!("https://exa{c}mple.com/o/r.git");
            // The URL check may already refuse it: then nothing reaches the ask.
            if let Ok(url) = check_url(&raw) {
                assert!(RemoteAsk::new(RemoteOp::Fetch, &url, "main").is_none());
            }
        }
    }

    // The facts the host found are part of what `y` approves.
    #[test]
    fn the_hosts_notes_are_part_of_the_question_after_the_url_flag() {
        let mut a = ask("https://example.com/o/r.git", "main");
        a.notes = vec!["first".into(), "second".into()];
        assert_eq!(a.notice().as_deref(), Some("first\nsecond"));
        a.changed = true;
        let notice = a.notice().unwrap();
        let lines: Vec<&str> = notice.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("origin URL changed"), "{notice}");
        assert_eq!(&lines[1..], ["first", "second"]);
    }

    // Spec (git-remote, Ask every time): a push names the commit, the host
    // first, the count and that it is counted against the local ref; the
    // subjects follow, at most the ones the host gave, then "and N more".
    #[test]
    fn a_push_question_names_the_sha_the_count_and_the_outgoing_subjects() {
        let url = check_url("https://example.com/o/r.git").unwrap();
        let mut a = RemoteAsk::new(RemoteOp::Push, &url, "feat/x").unwrap();
        a.head = Some("0123456789abcdef0123456789abcdef01234567".into());
        a.old = Some("f".repeat(40));
        a.commits = vec!["second".into(), "first".into()];
        a.more = 3;
        let target = a.target();
        assert!(target.starts_with("push 0123456 to example.com: origin/feat/x (5 commits; counted against the local origin/feat/x;"), "{target}");
        assert!(!target.contains('\n'));
        let notice = a.notice().unwrap();
        let lines: Vec<&str> = notice.lines().collect();
        assert_eq!(
            lines,
            [
                "commits to send, newest first:",
                "  second",
                "  first",
                "and 3 more"
            ]
        );
        a.old = None;
        a.commits = vec!["only".into()];
        a.more = 0;
        let fresh = a.target();
        assert!(
            fresh.contains("(1 commit; counted against the local origin refs;"),
            "{fresh}"
        );
    }

    // 3.11: a URL that is not the one approved last flags itself.
    #[test]
    fn a_changed_url_is_flagged_in_the_question() {
        let mut a = ask("https://example.com/o/r.git", "main");
        assert_eq!(a.notice(), None);
        a.changed = true;
        let notice = a.notice().unwrap();
        assert!(
            notice.contains("origin URL changed since you last approved it"),
            "{notice}"
        );
    }

    /// The levels of the headings of a README, outside code blocks.
    fn levels(readme: &str) -> Vec<usize> {
        let mut fenced = false;
        let mut out = Vec::new();
        for line in readme.lines() {
            if line.starts_with("```") {
                fenced = !fenced;
            } else if !fenced && line.starts_with('#') {
                out.push(line.chars().take_while(|c| *c == '#').count());
            }
        }
        out
    }

    /// The remote git section: from its heading to the next of its level.
    fn remote_section<'a>(readme: &'a str, heading: &str) -> &'a str {
        let from = readme.find(heading).expect("the section exists");
        let rest = &readme[from + heading.len()..];
        &rest[..rest.find("\n#### ").expect("a section follows")]
    }

    // Task 3.9: the two READMEs are one document in two languages: the same
    // headings in the same order, and the remote git section says the same
    // things (one bullet per rule, the same code spans a rule is made of).
    #[test]
    fn readmes_same_headings_and_code() {
        let en = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"));
        let es = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/README.es.md"));
        assert_eq!(levels(en), levels(es), "the headings");
        for (heading_en, heading_es) in [
            (
                "#### Remote git: `git_fetch`",
                "#### Git remoto: `git_fetch`",
            ),
            ("#### Remote git: `git_pull`", "#### Git remoto: `git_pull`"),
            ("#### Remote git: `git_push`", "#### Git remoto: `git_push`"),
        ] {
            same_section(
                remote_section(en, heading_en),
                remote_section(es, heading_es),
            );
        }
    }

    fn same_section(en: &str, es: &str) {
        let bullets = |text: &str| text.lines().filter(|l| l.starts_with("- ")).count();
        assert_eq!(bullets(en), bullets(es), "one bullet per rule");
        for word in [
            "git_fetch",
            "https",
            "ssh",
            "origin",
            "insteadOf",
            "includeIf",
        ] {
            let quoted = format!("`{word}`");
            assert_eq!(en.contains(&quoted), es.contains(&quoted), "{word}");
        }
    }
}

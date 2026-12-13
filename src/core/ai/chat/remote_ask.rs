//! The ask of a remote git tool (#973): what the user reads before `git_fetch`
//! (later `git_pull` and `git_push`) reaches `origin` with their credentials.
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
            changed: false,
            notes: Vec::new(),
            worker: None,
        })
    }

    /// The first line: what happens, to which branch, and the host first.
    pub fn target(&self) -> String {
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
        let lines: Vec<String> = changed.into_iter().chain(self.notes.clone()).collect();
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
}

//! The board of a folder that takes no tasks: it stays open and says why.

use super::orchestra_toggle::screen_at;
use super::tasks::{TOO_BROAD, git_cmds, own, prompt, refused};
use super::*;
use crate::core::ai::memory::local::port::LocalReply;

#[test]
fn a_refused_folder_says_why_and_offers_no_key() {
    let mut a = launched(80, 25).with_env(Some("/bin/zsh"), None, "/home/ana".into());
    press(&mut a, "B");
    let seq = own(&a);
    let effects = a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq,
        repo: None,
        reply: refused(),
    }));
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    assert_eq!((a.input(), a.notice()), (InputMode::Tasks, Some(TOO_BROAD)));
    insta::assert_snapshot!("board_plain_too_broad", screen_at(&a, 80, 25));
    for c in "+armdbsxco".chars() {
        let_go();
        a.update(key('Q'));
        let effects = a.update(key(c));
        assert!(effects.is_empty(), "{c}: {effects:?}");
        assert_eq!((prompt(&a), a.notice()), (None, Some(TOO_BROAD)), "{c}");
    }
}

//! S1i: judgment day round 4 fixes (#973, design 11.9). No network, no real
//! `~/.ssh` or git config.

use super::*;

// --- 1. tip refs never conflict as files and folders ---

#[tokio::test]
async fn tips_of_a_branch_and_of_its_prefix_branch_coexist_in_any_order() {
    let fx = fx();
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    let c1 = bring(&fx, &net, &s, "main").await;
    let vetted = vet(&net, &read, &s, RemoteOp::Fetch, None).await.unwrap();
    for branch in ["feat", "feat/x", "feat", "g/h/i", "g/h", "g"] {
        let r = set_tip(&net, &read, &s, &vetted, branch, &c1).await;
        assert!(r.is_ok(), "{branch}: {r:?}");
    }
    // main, feat, feat/x, g/h/i, g/h and g: six refs, none lost.
    assert_eq!(tips(&net, &read, &s).await.unwrap().len(), 6);
}

#[tokio::test]
async fn pushing_feat_then_feat_x_then_feat_keeps_every_tip() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1"]);
    let out = jx.export(&net, &s, &h).await.unwrap();
    install_export(&net, &read, &s, out, &h).await.unwrap();
    for name in ["feat", "feat/x", "feat"] {
        let vetted = vet(&net, &read, &s, RemoteOp::Push, None).await.unwrap();
        let branch = check_push_branch(name, &[]).unwrap();
        let done = push(&net, &read, &s, &vetted, &h, &branch).await;
        let done = done.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(succeeded(&done), "{name}: {}", text(&done));
        // The remote cannot hold both names at once: the branch is merged and
        // deleted there, the store keeps its tip.
        fx.sb
            .git(&fx.remote, &["update-ref", "-d", &format!("refs/heads/{name}")]);
    }
    let held = tips(&net, &read, &s).await.unwrap();
    assert_eq!(held.iter().filter(|t| **t == h).count(), 2, "{held:?}");
}

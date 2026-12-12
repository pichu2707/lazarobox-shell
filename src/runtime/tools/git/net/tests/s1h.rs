//! S1h: fail-closed config reading, proxy and resolver hardening (#973,
//! design 11.7). No network, no real `~/.ssh` or git config.

use super::*;

// --- 12.1 getpwuid_r ---

#[test]
fn passwd_home_grows_its_buffer_on_erange_and_stops_at_the_cap() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let wide = home_of(uid, PW_MAX, PW_MAX).expect("the user has a passwd entry");
    assert!(wide.is_absolute(), "{wide:?}");
    assert_eq!(home_of(uid, 1, PW_MAX), Some(wide), "ERANGE retries");
    assert_eq!(home_of(uid, 1, 1), None, "a buffer that cannot grow fails");
    assert_eq!(passwd_home(), home_of(uid, PW_START, PW_MAX));
    assert_eq!(home_of(libc::uid_t::MAX - 1, PW_START, PW_MAX), None);
}

// --- 12.2 ssh Include fails closed; 12.4 -F ---

/// A user ssh config with `text` in a sandbox passwd home (`~/.ssh/config`).
/// Returns the config file and the passwd home.
fn user_ssh(fx: &Fx, text: &str) -> (PathBuf, PathBuf) {
    let home = fx.sb.path("pw-home");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let file = home.join(".ssh/config");
    std::fs::write(&file, text).unwrap();
    (file, home)
}

fn listed(fx: &Fx, text: &str) -> Result<Vec<PathBuf>, NetFault> {
    let (file, home) = user_ssh(fx, text);
    ssh_config_files(Some(&file), Some(&home))
}

fn refused(r: Result<Vec<PathBuf>, NetFault>, what: &str) {
    assert!(matches!(r, Err(NetFault::Config(_))), "{what}: {r:?}");
}

#[test]
fn an_include_that_cannot_be_read_or_decoded_is_refused() {
    let fx = fx();
    let ssh = fx.sb.path("pw-home/.ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    // `plain/x`: a regular file in the place of a folder (ENOTDIR, not "missing").
    std::fs::write(ssh.join("plain"), "").unwrap();
    refused(listed(&fx, "Include plain/x\n"), "unreadable include");
    std::fs::write(ssh.join("binary"), [0xff, 0xfe, 0x00]).unwrap();
    refused(listed(&fx, "Include binary\n"), "non-UTF-8 include");
    refused(
        listed(&fx, "Include plain/*\n"),
        "glob in an unreadable dir",
    );
    // controls: a missing literal and a missing glob folder are listed, not read
    let ok = listed(&fx, "Include nothere\nInclude gone/*\n").unwrap();
    assert!(ok.contains(&ssh.join("nothere")), "{ok:?}");
}

#[test]
fn an_include_chain_past_the_depth_or_file_cap_is_refused() {
    let fx = fx();
    let ssh = fx.sb.path("pw-home/.ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    let chain = |len: usize| {
        for n in 0..len {
            std::fs::write(ssh.join(format!("c{n}")), format!("Include c{}\n", n + 1)).unwrap();
        }
        std::fs::write(ssh.join(format!("c{len}")), "").unwrap();
        listed(&fx, "Include c0\n")
    };
    assert!(chain(3).is_ok(), "a short chain is fine");
    refused(chain(12), "a chain past the depth cap");
    let many: String = (0..70).map(|n| format!("Include m{n}\n")).collect();
    refused(listed(&fx, &many), "more files than the cap");
}

#[test]
fn an_include_token_or_glob_that_cannot_be_expanded_is_refused() {
    let fx = fx();
    for text in [
        "Include %d/x\n",
        "Include ${HOME}/x\n",
        "Include ~bob/x\n",
        "Include */x\n",
        "Include conf.[ab]\n",
        "Include \"unterminated\n",
    ] {
        refused(listed(&fx, text), text);
    }
    let ssh = fx.sb.path("pw-home/.ssh");
    let ok = listed(&fx, "Include \"my dir/f\"\n").unwrap();
    assert!(ok.contains(&ssh.join("my dir/f")), "{ok:?}");
}

#[test]
fn relative_includes_read_against_the_ssh_dir_and_tilde_against_the_passwd_home() {
    let fx = fx();
    let (_, home) = user_ssh(&fx, "");
    // a user config that does not sit in `~/.ssh` still resolves there
    let elsewhere = fx.sb.path("elsewhere/config");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    std::fs::write(&elsewhere, "Include rel\nInclude ~/x\n").unwrap();
    let files = ssh_config_files(Some(&elsewhere), Some(&home)).unwrap();
    assert!(files.contains(&home.join(".ssh/rel")), "{files:?}");
    assert!(files.contains(&home.join("x")), "{files:?}");
    // without a passwd home, nothing relative or `~` can be judged
    refused(ssh_config_files(Some(&elsewhere), None), "no passwd home");
}

#[test]
fn the_system_ssh_config_is_not_listed_because_dash_f_skips_it() {
    let fx = fx();
    let files = listed(&fx, "Host x\n").unwrap();
    assert!(
        !files.iter().any(|f| f.starts_with("/etc/ssh")),
        "{files:?}"
    );
    assert_eq!(ssh_config_files(None, None).unwrap(), Vec::<PathBuf>::new());
}

#[test]
fn files_named_by_ssh_g_resolve_tilde_against_the_passwd_home_and_refuse_the_rest() {
    let home = Path::new("/home/pw");
    let text = "userknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2\nidentityagent ~/agent.sock\nglobalknownhostsfile /etc/ssh/ssh_known_hosts\nidentityagent none\n";
    let files = files_named_by(text, Some(home)).unwrap();
    for want in [
        "/home/pw/.ssh/known_hosts",
        "/home/pw/.ssh/known_hosts2",
        "/home/pw/agent.sock",
        "/etc/ssh/ssh_known_hosts",
    ] {
        assert!(files.contains(&PathBuf::from(want)), "{want} in {files:?}");
    }
    assert!(files_named_by(text, None).is_err(), "no passwd home");
    for bad in [
        "userknownhostsfile ~bob/kh\n",
        "userknownhostsfile %d/kh\n",
        "identityagent $AGENT_DIR/sock\n",
    ] {
        let r = files_named_by(bad, Some(home));
        assert!(matches!(r, Err(NetFault::Config(_))), "{bad}: {r:?}");
    }
}

// The hole: `ssh -G` prints `~/.ssh/known_hosts` unexpanded, and a passwd home
// that a worker can write was never judged for it.
#[tokio::test]
async fn ssh_g_refuses_a_tilde_known_hosts_file_in_a_writable_passwd_home() {
    let fx = fx();
    let s = fx.scratch();
    let g = format!("{}.g", fx.ssh.display());
    std::fs::write(&g, "userknownhostsfile ~/.ssh/known_hosts\n").unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.writable = vec![std::fs::canonicalize(&fx.work).unwrap()];
    ctx.setup.passwd_home = Some(fx.work.clone());
    let r = check_resolved_host(&ctx, &fx.read(), &s, &fx.url()).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
    ctx.setup.passwd_home = Some(fx.sb.path("pw-home"));
    assert!(
        check_resolved_host(&ctx, &fx.read(), &s, &fx.url())
            .await
            .is_ok()
    );
}

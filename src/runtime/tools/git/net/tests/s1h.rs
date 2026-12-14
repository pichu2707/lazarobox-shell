//! S1h: fail-closed config reading, proxy and resolver hardening (#973,
//! design 11.7). No network, no real `~/.ssh` or git config.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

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
    // Not `uid_t::MAX - 1`: macOS names it `nobody`, with a home.
    assert_eq!(home_of(libc::uid_t::MAX / 2 - 7, PW_START, PW_MAX), None);
}

// --- 12.2 ssh Include fails closed; 12.4 -F ---

/// A user ssh config with `text` in a sandbox passwd home (`~/.ssh/config`).
/// Returns the config file and the passwd home.
pub(super) fn user_ssh(fx: &Fx, text: &str) -> (PathBuf, PathBuf) {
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

/// The refusal must be this variant, not any refusal.
fn refused(r: Result<Vec<PathBuf>, NetFault>, what: &str, want: impl Fn(&NetFault) -> bool) {
    assert!(matches!(&r, Err(fault) if want(fault)), "{what}: {r:?}");
}

fn ssh_why(why: SshConfigWhy) -> impl Fn(&NetFault) -> bool {
    move |fault| matches!(fault, NetFault::SshConfig(_, got) if *got == why)
}

fn is_include(fault: &NetFault) -> bool {
    matches!(fault, NetFault::Include(_))
}

#[test]
fn an_include_that_cannot_be_read_or_decoded_is_refused() {
    let fx = fx();
    let ssh = fx.sb.path("pw-home/.ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    // `plain/x`: a regular file in the place of a folder (ENOTDIR, not "missing").
    std::fs::write(ssh.join("plain"), "").unwrap();
    refused(
        listed(&fx, "Include plain/x\n"),
        "unreadable include",
        ssh_why(SshConfigWhy::Unreadable),
    );
    std::fs::write(ssh.join("binary"), [0xff, 0xfe, 0x00]).unwrap();
    refused(
        listed(&fx, "Include binary\n"),
        "non-UTF-8 include",
        ssh_why(SshConfigWhy::NotUtf8),
    );
    refused(
        listed(&fx, "Include plain/*\n"),
        "glob in an unreadable dir",
        ssh_why(SshConfigWhy::Unreadable),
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
    refused(
        chain(12),
        "a chain past the depth cap",
        ssh_why(SshConfigWhy::TooDeep),
    );
    let many: String = (0..70).map(|n| format!("Include m{n}\n")).collect();
    refused(
        listed(&fx, &many),
        "more files than the cap",
        ssh_why(SshConfigWhy::TooMany),
    );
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
        refused(listed(&fx, text), text, is_include);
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
    refused(
        ssh_config_files(Some(&elsewhere), None),
        "no passwd home",
        is_include,
    );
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
        assert!(matches!(r, Err(NetFault::Include(_))), "{bad}: {r:?}");
    }
}

// The hole: `ssh -G` prints `~/.ssh/known_hosts` unexpanded, and a passwd home
// that a worker can write was never judged for it.
#[tokio::test]
async fn ssh_g_refuses_a_tilde_known_hosts_file_in_a_writable_passwd_home() {
    let fx = fx();
    let s = fx.store();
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

// --- 12.5 proxy ---

fn global_config(fx: &Fx, text: &str) {
    std::fs::write(fx.sb.home().join(".gitconfig"), text).unwrap();
}

#[tokio::test]
async fn a_remote_proxy_is_refused_at_vet() {
    let fx = fx();
    let (s, ctx) = (fx.store(), pinning_ctx(&fx));
    let https = "[url \"https://pull.example.com/\"]\n\tinsteadOf = ssh://git@scratch.invalid/\n";
    global_config(&fx, &format!("{https}[remote \"lbx\"]\n\tproxy =\n"));
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await;
    assert!(r.is_ok(), "an empty remote proxy means none: {r:?}");
    global_config(
        &fx,
        &format!("{https}[remote \"lbx\"]\n\tproxy = http://p.invalid:3128\n"),
    );
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await;
    assert!(
        matches!(r, Err(NetFault::Failed(NetFailure::ProxySet))),
        "{r:?}"
    );
}

/// What real git says `key` is for `url`, run with the argv of an https step.
async fn step_value(fx: &Fx, url: &str, words: Vec<&str>) -> String {
    let s = fx.store();
    let target = Target {
        url: check_url(url).unwrap(),
        host: "example.com".to_owned(),
        alias: "example.com".to_owned(),
        ip: "203.0.113.7".parse().unwrap(),
    };
    let mut argv = net_base(s.safe());
    argv.extend(words.into_iter().map(str::to_owned));
    let ctx = fx.ctx();
    let done = exec(
        &ctx,
        &fx.read(),
        &ctx.git,
        pinned(argv, &target),
        s.path(),
        None,
    )
    .await;
    text(&done.unwrap()).trim().to_owned()
}

// A proxy added between the vetting and the step, in any of the three places
// git looks, has no effect: the argv of the step clears it. A scoped
// `http.<url>.curloptResolve` of the user does not beat the pin either.
#[tokio::test]
async fn the_step_argv_clears_a_proxy_and_a_scoped_resolve_set_after_vetting() {
    let fx = fx();
    let url = "https://example.com/o/r.git";
    global_config(
        &fx,
        "[http]\n\tproxy = http://a.invalid:3128\n\
         [http \"https://example.com/o/r.git\"]\n\tproxy = http://b.invalid:3128\n\
         \tcurloptResolve = example.com:443:10.0.0.1\n\
         [remote \"lbx\"]\n\tproxy = http://c.invalid:3128\n",
    );
    assert_eq!(
        step_value(
            &fx,
            url,
            vec!["config", "--get-urlmatch", "http.proxy", url]
        )
        .await,
        ""
    );
    assert_eq!(
        step_value(&fx, url, vec!["config", "--get", "remote.lbx.proxy"]).await,
        ""
    );
    let resolve = step_value(
        &fx,
        url,
        vec!["config", "--get-urlmatch", "http.curloptResolve", url],
    )
    .await;
    assert_eq!(resolve, "example.com:443:203.0.113.7");
}

// --- 12.6 DNS, 12.7 is_own on the pinned address ---

/// A resolver for the lookup tests: what it answers, how long it blocks, and
/// what it was asked.
#[derive(Debug, Default)]
struct Probe {
    ips: Vec<Ip>,
    fail: bool,
    own: Vec<Ip>,
    block: Duration,
    running: AtomicUsize,
    peak: AtomicUsize,
    asked_own: Mutex<Vec<Ip>>,
}

impl Resolver for Probe {
    fn lookup(&self, _host: &str) -> io::Result<Vec<Ip>> {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(self.block);
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.fail {
            return Err(io::Error::other("no such host"));
        }
        Ok(self.ips.clone())
    }

    fn is_own(&self, ip: Ip) -> bool {
        self.asked_own.lock().unwrap().push(ip);
        self.own.contains(&ip)
    }
}

fn probe_ctx(fx: &Fx, probe: &Arc<Probe>, timeout: Duration) -> NetCtx {
    let mut ctx = fx.ctx();
    ctx.setup.resolver = probe.clone();
    ctx.setup.timeout = timeout;
    ctx
}

fn gate() -> (&'static AtomicUsize, usize) {
    (Box::leak(Box::new(AtomicUsize::new(0))), LOOKUPS_MAX)
}

fn names(host: &str) -> (String, String) {
    (host.to_owned(), host.to_owned())
}

const V: (u32, u32) = (2, 47);

#[test]
fn the_lookup_budget_is_shorter_than_a_long_step_timeout_and_never_longer() {
    assert_eq!(lookup_budget(Duration::from_secs(60)), LOOKUP_BUDGET);
    assert_eq!(
        lookup_budget(Duration::from_secs(120)),
        Duration::from_secs(10)
    );
    assert_eq!(
        lookup_budget(Duration::from_secs(3)),
        Duration::from_secs(3)
    );
}

#[tokio::test]
async fn lookup_timeout_and_unreachable_carry_the_host_that_was_looked_up() {
    let fx = fx();
    let url = || check_url("ssh://git@scratch.invalid/o/r.git").unwrap();
    // an ssh alias leads to another host than the URL's
    let slow = Arc::new(Probe {
        block: Duration::from_millis(300),
        ips: vec!["203.0.113.7".parse().unwrap()],
        ..Probe::default()
    });
    let ctx = probe_ctx(&fx, &slow, Duration::from_millis(50));
    let r = pin_gated(&ctx, url(), names("real.example.net"), V, gate()).await;
    let Err(NetFault::Failed(failure)) = r else {
        panic!("{r:?}")
    };
    assert_eq!(
        failure,
        NetFailure::LookupTimeout("real.example.net".to_owned())
    );
    let notice = failure.notice(&url(), RemoteOp::Fetch, "main", ctx.timeout);
    assert!(
        notice.contains("real.example.net") && !notice.contains("scratch.invalid"),
        "{notice}"
    );
    for probe in [
        Probe {
            fail: true,
            ..Probe::default()
        },
        Probe::default(), // answers with no address at all
    ] {
        let ctx = probe_ctx(&fx, &Arc::new(probe), Duration::from_secs(5));
        let r = pin_gated(&ctx, url(), names("real.example.net"), V, gate()).await;
        let Err(NetFault::Failed(failure)) = r else {
            panic!("{r:?}")
        };
        let want = NetFailure::Unreachable(Some("real.example.net".to_owned()));
        assert_eq!(failure, want);
        let notice = failure.notice(&url(), RemoteOp::Fetch, "main", ctx.timeout);
        assert!(notice.contains("real.example.net"), "{notice}");
    }
}

#[tokio::test]
async fn at_most_four_lookups_run_at_once_and_each_ends_within_its_budget() {
    let fx = fx();
    let probe = Arc::new(Probe {
        block: Duration::from_millis(400),
        ips: vec!["203.0.113.7".parse().unwrap()],
        ..Probe::default()
    });
    let ctx = probe_ctx(&fx, &probe, Duration::from_millis(100));
    let gate = gate();
    let url = || check_url("https://example.com/o/r.git").unwrap();
    let hosts = [
        "a.example",
        "b.example",
        "c.example",
        "d.example",
        "e.example",
    ];
    let started = std::time::Instant::now();
    let results =
        futures::future::join_all(hosts.map(|h| pin_gated(&ctx, url(), names(h), V, gate))).await;
    assert!(
        started.elapsed() < Duration::from_millis(350),
        "{:?}",
        started.elapsed()
    );
    for (host, r) in hosts.iter().zip(results) {
        let Err(NetFault::Failed(NetFailure::LookupTimeout(named))) = r else {
            panic!("{host}: {r:?}")
        };
        assert_eq!(named, *host);
    }
    // the threads outlive the timeout: the slots stay taken until they return
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        probe.peak.load(Ordering::SeqCst) <= LOOKUPS_MAX,
        "{probe:?}"
    );
    assert_eq!(probe.running.load(Ordering::SeqCst), 0);
    assert_eq!(
        gate.0.load(Ordering::SeqCst),
        0,
        "every slot was given back"
    );
}

// Design 11.7: only the address that is pinned is asked about `is_own`; the
// others are never connected to, so an own v6 next to a public v4 is fine.
#[tokio::test]
async fn is_own_is_asked_only_for_the_pinned_address() {
    let fx = fx();
    let (v4, v6): (Ip, Ip) = (
        "203.0.113.7".parse().unwrap(),
        "2001:db8::5".parse().unwrap(),
    );
    let url = || check_url("https://example.com/o/r.git").unwrap();
    let ask = |own: Ip| {
        let probe = Arc::new(Probe {
            ips: vec![v6, v4],
            own: vec![own],
            ..Probe::default()
        });
        (probe_ctx(&fx, &probe, Duration::from_secs(5)), probe)
    };
    let (ctx, probe) = ask(v6);
    let target = pin_gated(&ctx, url(), names("example.com"), V, gate()).await;
    assert_eq!(
        target.unwrap().ip,
        v4,
        "an own v6 that is not pinned is accepted"
    );
    assert_eq!(
        *probe.asked_own.lock().unwrap(),
        [v4],
        "only the pinned one is asked"
    );
    let (ctx, probe) = ask(v4);
    let r = pin_gated(&ctx, url(), names("example.com"), V, gate()).await;
    assert!(matches!(r, Err(NetFault::LocalHost(_))), "{r:?}");
    assert_eq!(*probe.asked_own.lock().unwrap(), [v4]);
}

// --- 12.8 the real-ssh tests do not skip quietly in CI ---

/// The real ssh at `path`. When it is missing the test skips with a message,
/// except in CI (`ci`), where a missing ssh fails the run: a skip there would
/// let the Match-block check pass without ever running.
pub(super) fn real_ssh_at(path: &Path, ci: bool) -> Option<PathBuf> {
    if path.exists() {
        return Some(path.to_path_buf());
    }
    assert!(
        !ci,
        "CI must have {}: its tests do not skip there",
        path.display()
    );
    eprintln!("SKIP: no {}", path.display());
    None
}

pub(super) fn real_ssh() -> Option<PathBuf> {
    real_ssh_at(Path::new("/usr/bin/ssh"), std::env::var_os("CI").is_some())
}

#[test]
fn the_real_ssh_tests_skip_off_ci_and_fail_in_ci_when_ssh_is_missing() {
    let here = Path::new("/bin/sh");
    assert_eq!(real_ssh_at(here, true), Some(here.to_path_buf()));
    assert_eq!(real_ssh_at(here, false), Some(here.to_path_buf()));
    let missing = Path::new("/nonexistent/ssh");
    assert_eq!(real_ssh_at(missing, false), None);
    let in_ci = std::panic::catch_unwind(|| real_ssh_at(missing, true));
    assert!(in_ci.is_err(), "a missing ssh in CI must fail the run");
}

// 3.19: one lookup gate per repo. A repo whose lookups hang (its slots all
// taken) leaves another repo's lookups free.
#[tokio::test]
async fn one_repo_with_hung_lookups_does_not_starve_another() {
    let fx = fx();
    let probe = Arc::new(Probe {
        ips: vec!["203.0.113.7".parse().unwrap()],
        ..Probe::default()
    });
    let ctx = probe_ctx(&fx, &probe, Duration::from_millis(200));
    let url = || check_url("https://example.com/o/r.git").unwrap();
    let (busy, free) = (gate_of("repo-aaaa-busy"), gate_of("repo-bbbb-free"));
    assert!(!std::ptr::eq(busy, free));
    assert!(std::ptr::eq(busy, gate_of("repo-aaaa-busy")));
    busy.store(LOOKUPS_MAX, Ordering::SeqCst);
    let stuck = pin_gated(&ctx, url(), names("a.example"), V, (busy, LOOKUPS_MAX)).await;
    assert!(
        matches!(stuck, Err(NetFault::Failed(NetFailure::LookupTimeout(_)))),
        "{stuck:?}"
    );
    let other = pin_gated(&ctx, url(), names("b.example"), V, (free, LOOKUPS_MAX)).await;
    assert!(other.is_ok(), "{other:?}");
    busy.store(0, Ordering::SeqCst);
}

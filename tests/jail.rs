//! The jail helper, for real: `lazarobox-shell __jail-exec` applies Landlock
//! and execs a program. Every test is skipped (with a message) when this
//! system cannot jail, so CI on an old kernel stays green. Set
//! `LAZAROBOX_REQUIRE_JAIL=1` to fail instead of skipping, so a CI job that is
//! meant to have Landlock cannot go green by silently testing nothing.

#![cfg(target_os = "linux")]

use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::Arc,
};

use futures::{FutureExt, future::BoxFuture};

use lazarobox_shell::{
    core::{
        ai::{
            chat::engine::ChatError,
            jail::{
                ELF_HEAD_BYTES, JailArgs, JailSpec, JailSupport, NOT_ENFORCED_MARKER, NetBind,
                Rlimits, STATUS_FD, STATUS_FD_VAR, elf_loader, exit_error,
            },
            tools::Call,
        },
        layout::PaneIds,
    },
    runtime::{
        jail::probe,
        mcp::{Dispatch, Hub, Outcome, shim},
    },
};

fn jail_available() -> bool {
    match probe() {
        JailSupport::Available { .. } => true,
        JailSupport::Unavailable(why) => {
            assert!(
                std::env::var_os("LAZAROBOX_REQUIRE_JAIL").is_none_or(|v| v != "1"),
                "LAZAROBOX_REQUIRE_JAIL=1 but this system cannot jail ({})",
                why.text()
            );
            eprintln!("skipped: no Landlock jail on this system ({})", why.text());
            false
        }
    }
}

fn canon(path: &str) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The system folders a dynamically linked program needs to load: read-only,
/// never executable (R29), and none of the folders that hold programs (the
/// same list `jail_spec` grants).
fn system_ro() -> Vec<PathBuf> {
    ["/usr/lib", "/usr/share", "/lib", "/lib64", "/etc"]
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect()
}

/// The program's ELF loader, as `jail_spec` is given it: the kernel opens it
/// with execute rights, so a dynamic program cannot start without it.
fn loader_of(program: &Path) -> Option<PathBuf> {
    let mut head = vec![0u8; ELF_HEAD_BYTES];
    let read = fs::File::open(program).and_then(|mut f| std::io::Read::read(&mut f, &mut head));
    let loader = elf_loader(&head[..read.expect("the program is readable")])?;
    Some(fs::canonicalize(loader).expect("the loader exists"))
}

fn job(program: &str, argv: &[&str], tweak: impl FnOnce(&mut JailSpec)) -> JailArgs {
    let program = canon(program);
    let mut spec = JailSpec {
        ro: system_ro(),
        rx: [Some(program.clone()), loader_of(&program)]
            .into_iter()
            .flatten()
            .collect(),
        ..JailSpec::default()
    };
    tweak(&mut spec);
    JailArgs {
        min_abi: None,
        arg0: None,
        spec,
        program,
        argv: argv.iter().map(OsString::from).collect(),
    }
}

fn run_raw(args: &[OsString]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
        .args(args)
        .env("LC_ALL", "C")
        .env("LAZAROBOX_TEST_MARK", "marker-value")
        .stdin(Stdio::null())
        .output()
        .expect("the helper starts")
}

fn run(job: &JailArgs) -> Output {
    run_raw(&job.render())
}

/// `run` for a program this test just wrote. Another test forking at that
/// moment holds its write handle until its child execs, so the helper's exec
/// fails with ETXTBSY for a moment; that one error is retried briefly.
fn run_written(job: &JailArgs) -> Output {
    let busy = format!("(os error {})", libc::ETXTBSY);
    let mut attempt = 0;
    loop {
        let out = run(job);
        if attempt < 4 && !out.status.success() && stderr(&out).contains(&busy) {
            attempt += 1;
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        }
        return out;
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Status 125 plus the marker line: what the app turns into a jail error.
fn assert_jail_error(out: &Output) {
    assert!(
        matches!(
            exit_error(out.status.code(), &stderr(out)),
            Some(ChatError::Jail(_))
        ),
        "{}",
        stderr(out)
    );
}

fn denied(out: &Output) -> bool {
    stderr(out).contains("Permission denied")
}

/// A temp dir with an `outside/secret` file, none of it in any rule.
fn secret_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "hunter2\n").unwrap();
    (dir, outside)
}

#[test]
fn a_read_outside_the_allow_list_fails_and_an_allowed_one_prints() {
    if !jail_available() {
        return;
    }
    let (_dir, outside) = secret_dir();
    let secret = outside.join("secret");
    let secret = secret.to_str().unwrap();

    let out = run(&job("/bin/cat", &[secret], |_| {}));
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(denied(&out), "{}", stderr(&out));
    assert!(!stdout(&out).contains("hunter2"));

    let out = run(&job("/bin/cat", &[secret], |s| s.ro.push(outside.clone())));
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "hunter2\n");
}

#[test]
fn a_write_fails_in_a_read_only_dir_and_works_in_a_read_write_one() {
    if !jail_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let ro = dir.path().join("ro");
    let rw = dir.path().join("rw");
    fs::create_dir(&ro).unwrap();
    fs::create_dir(&rw).unwrap();
    let in_ro = ro.join("f");
    let in_rw = rw.join("f");
    let rules = |s: &mut JailSpec| {
        s.ro.push(ro.clone());
        s.rw.push(rw.clone());
    };

    let out = run(&job("/usr/bin/touch", &[in_ro.to_str().unwrap()], rules));
    assert!(!out.status.success());
    assert!(denied(&out), "{}", stderr(&out));
    assert!(!in_ro.exists());

    let out = run(&job("/usr/bin/touch", &[in_rw.to_str().unwrap()], rules));
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(in_rw.exists());
}

#[test]
fn a_file_rule_covers_that_file_and_not_its_siblings() {
    if !jail_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let granted = dir.path().join("granted");
    let other = dir.path().join("other");
    fs::write(&granted, "g").unwrap();
    fs::write(&other, "o").unwrap();

    let out = run(&job("/bin/cat", &[granted.to_str().unwrap()], |s| {
        s.ro_files.push(granted.clone())
    }));
    assert_eq!(stdout(&out), "g", "{}", stderr(&out));

    let out = run(&job("/bin/cat", &[other.to_str().unwrap()], |s| {
        s.ro_files.push(granted.clone())
    }));
    assert!(denied(&out), "{}", stderr(&out));
}

#[test]
fn a_minimum_abi_above_the_kernels_exits_125_and_never_execs() {
    if !jail_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("marker");
    let mut j = job("/usr/bin/touch", &[marker.to_str().unwrap()], |s| {
        s.rw.push(dir.path().to_path_buf())
    });
    j.min_abi = Some(99);
    let out = run(&j);
    assert_eq!(out.status.code(), Some(125));
    assert_jail_error(&out);
    assert!(!marker.exists(), "the program must not run");

    // The same job without the floor does run.
    j.min_abi = None;
    assert!(run(&j).status.success());
    assert!(marker.exists());
}

#[test]
fn a_rule_that_cannot_be_applied_refuses_to_run() {
    if !jail_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("marker");
    let missing = dir.path().join("does-not-exist");
    let out = run(&job("/usr/bin/touch", &[marker.to_str().unwrap()], |s| {
        s.rw.push(dir.path().to_path_buf());
        s.ro.push(missing.clone());
    }));
    assert_eq!(out.status.code(), Some(125), "{}", stderr(&out));
    assert_jail_error(&out);
    assert!(!marker.exists());
}

#[test]
fn bad_helper_arguments_exit_125_without_running_anything() {
    if !jail_available() {
        return;
    }
    for args in [
        vec!["__jail-exec", "--rx", "/usr/bin/touch"],
        vec!["__jail-exec", "--", "relative/program"],
        vec!["__jail-exec", "--bogus", "/x", "--", "/usr/bin/true"],
    ] {
        let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
        let out = run_raw(&args);
        assert_eq!(out.status.code(), Some(125), "{args:?}: {}", stderr(&out));
        assert_jail_error(&out);
    }
}

#[test]
fn the_program_runs_with_no_new_privs() {
    if !jail_available() {
        return;
    }
    let out = run(&job(
        "/usr/bin/grep",
        &["NoNewPrivs", "/proc/self/status"],
        |s| s.ro.push(PathBuf::from("/proc/self")),
    ));
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("NoNewPrivs:\t1"), "{}", stdout(&out));
}

#[test]
fn only_the_granted_programs_can_be_executed() {
    if !jail_available() {
        return;
    }
    // `env` is the one exact helper; it tries to execve each target.
    let mut tried = 0;
    for target in ["/usr/bin/ssh", "/usr/bin/curl", "/bin/sh"] {
        if !Path::new(target).exists() {
            eprintln!("note: {target} is not installed here, its EACCES check is skipped");
            continue;
        }
        tried += 1;
        let out = run(&job("/usr/bin/env", &[target, "-c", "true"], |_| {}));
        assert!(!out.status.success(), "{target} ran");
        assert!(denied(&out), "{target}: {}", stderr(&out));
    }
    assert!(tried >= 1, "/bin/sh always exists");
}

#[test]
fn the_granted_helper_runs_and_its_shared_libraries_load() {
    if !jail_available() {
        return;
    }
    let out = run(&job("/usr/bin/env", &[], |_| {}));
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("LAZAROBOX_TEST_MARK=marker-value"),
        "{}",
        stdout(&out)
    );
    assert!(
        !stderr(&out).contains("error while loading"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn an_execute_rule_on_a_folder_runs_what_lives_inside_it() {
    if !jail_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("pkg");
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&package).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    for folder in [&package, &elsewhere] {
        fs::copy("/usr/bin/true", folder.join("tool")).unwrap();
    }
    let loader = loader_of(Path::new("/usr/bin/true")).unwrap();
    let run_tool = |inside: &Path| {
        let program = fs::canonicalize(inside.join("tool")).unwrap();
        let args = JailArgs {
            min_abi: None,
            arg0: None,
            spec: JailSpec {
                ro: system_ro(),
                rx: vec![package.clone(), loader.clone()],
                ..JailSpec::default()
            },
            program,
            argv: Vec::new(),
        };
        run_written(&args)
    };

    let out = run_tool(&package);
    assert!(out.status.success(), "{}", stderr(&out));
    let out = run_tool(&elsewhere);
    assert_eq!(out.status.code(), Some(127), "{}", stderr(&out));
    assert!(denied(&out), "{}", stderr(&out));
}

#[test]
fn a_cli_exiting_125_by_itself_is_not_a_jail_error() {
    if !jail_available() {
        return;
    }
    // `env` execs `false`-like programs? Use `sh`-free coreutils: `timeout`
    // exits 125 only for its own failures, so use a bad option to get 125.
    let out = run(&job("/usr/bin/timeout", &["--bogus-option"], |_| {}));
    assert_eq!(out.status.code(), Some(125), "{}", stderr(&out));
    assert_eq!(exit_error(out.status.code(), &stderr(&out)), None);
}

#[test]
fn a_jailed_program_cannot_listen_on_tcp_but_can_still_connect() {
    if !jail_available() {
        return;
    }
    if probe_abi() < 4 {
        eprintln!("skipped: ABI below 4 has no TCP rules");
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let python = python.to_str().unwrap();
    let bind = "import socket\ntry:\n socket.socket().bind(('127.0.0.1',0))\n print('BOUND')\nexcept OSError as e:\n print('ERR',e.errno)\n";
    let out = run(&job(python, &["-S", "-c", bind], |_| {}));
    assert_eq!(stdout(&out).trim(), "ERR 13", "{}", stderr(&out));

    // Outgoing connections stay allowed: the CLIs need their APIs.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = format!(
        "import socket\nsocket.create_connection(('127.0.0.1',{port}),2)\nprint('CONNECTED')\n"
    );
    let out = run(&job(python, &["-S", "-c", &connect], |_| {}));
    assert_eq!(stdout(&out).trim(), "CONNECTED", "{}", stderr(&out));
}

fn probe_abi() -> u32 {
    match probe() {
        JailSupport::Available { abi, .. } => abi,
        JailSupport::Unavailable(_) => 0,
    }
}

#[test]
fn the_granted_loader_cannot_run_a_program_whose_folder_is_not_readable() {
    if !jail_available() {
        return;
    }
    // Landlock does not gate `mmap(PROT_EXEC)`: a program the process may READ
    // can be run by the ELF loader it was granted, although a direct execve of
    // it is denied. PR17 narrowed the read-only system folders to libraries
    // and data so that `/usr/bin` is not readable.
    let probe = canon("/usr/bin/true");
    let loader = loader_of(&probe).expect("true is dynamically linked");
    let through_loader = |ro: Vec<PathBuf>| {
        run(&JailArgs {
            min_abi: None,
            arg0: None,
            spec: JailSpec {
                ro,
                rx: vec![loader.clone()],
                ..JailSpec::default()
            },
            program: loader.clone(),
            argv: vec![probe.clone().into_os_string()],
        })
    };

    let out = through_loader(system_ro());
    assert!(!out.status.success(), "the trampoline ran a program");
    assert!(denied(&out), "{}", stderr(&out));

    // Control: with `/usr` readable the same command runs, so the narrowing is
    // what closes it.
    let mut wide = system_ro();
    wide.push(PathBuf::from("/usr"));
    let out = through_loader(wide);
    assert!(out.status.success(), "{}", stderr(&out));
}

/// Answers every tool call with "done".
struct Done;

impl Dispatch for Done {
    fn cloud(&self) -> bool {
        false
    }

    fn call(&self, _call: Call) -> BoxFuture<'static, Outcome> {
        async {
            Outcome {
                text: "done".into(),
                is_error: false,
            }
        }
        .boxed()
    }
}

/// The one grant the shim needs, shared by every test that models it so they
/// cannot drift: rx on the app binary and its ELF loader (a `job` does the
/// first; the loader is added when `program` is something else) and an
/// `rw_file` rule on the socket. No folder.
///
/// Landlock note: the socket rule binds to the inode, so the socket must be
/// bound before the helper starts and a rebind invalidates it. Below ABI 9,
/// connecting to a pathname socket is not gated at all. ABI 9 adds
/// `LANDLOCK_ACCESS_FS_RESOLVE_UNIX`, which the pinned crate (0.4.7) already
/// handles in `from_all`; `AccessFs::from_file` includes it, so this rule
/// keeps the shim connecting there.
fn with_shim_grant(spec: &mut JailSpec, socket: &Path) {
    let bin = canon(env!("CARGO_BIN_EXE_lazarobox-shell"));
    for path in [Some(bin.clone()), loader_of(&bin)].into_iter().flatten() {
        if !spec.rx.contains(&path) {
            spec.rx.push(path);
        }
    }
    spec.rw_files.push(socket.to_path_buf());
}

#[test]
fn the_shim_runs_jailed_with_only_its_binary_and_the_socket_and_connects() {
    if !jail_available() {
        return;
    }
    let abi = probe_abi();
    eprintln!("note: Landlock ABI {abi} on this kernel");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut hub = rt.block_on(async { Hub::new(&[dir.path().join("run")]).unwrap() });
    let pane = PaneIds::default().alloc();
    let started = rt
        .block_on(async {
            hub.open(
                pane,
                Arc::new(Done),
                Default::default(),
                lazarobox_shell::core::ai::tools::registry::FamilySet::LEGACY,
            )
        })
        .unwrap();
    let socket = started.socket.clone();

    let bin = env!("CARGO_BIN_EXE_lazarobox-shell");
    let argv = [shim::SUBCOMMAND, socket.to_str().unwrap()];
    let mut child = Command::new(bin)
        .args(job(bin, &argv, |s| with_shim_grant(s, &socket)).render())
        .env("LC_ALL", "C")
        // An engine launched from a lazarobox pane carries this marker.
        .env("LAZAROBOX", "1")
        .env(shim::TOKEN_ENV, started.token.reveal())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the helper starts");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"1\"}}}\n",
        )
        .unwrap();
    let mut reply = String::new();
    stdout.read_line(&mut reply).unwrap();
    drop(stdin);
    let status = child.wait().unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    assert!(
        reply.contains("\"result\""),
        "reply {reply:?}, stderr {err}"
    );
    assert!(status.success(), "{status:?}: {err}");
    rt.block_on(async { hub.close(pane) });
}

#[test]
fn the_jail_that_runs_the_shim_still_denies_curl_and_the_ssh_dir() {
    if !jail_available() {
        return;
    }
    // The very grant of the test above, on a really bound socket.
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let shim_grant = |s: &mut JailSpec| with_shim_grant(s, &socket);

    // `env` stands in for the engine: with the shim's rights in force it must
    // still be unable to start `curl` or read `~/.ssh`.
    let mut tried = 0;
    for target in ["/usr/bin/curl", "/usr/bin/ssh"] {
        if !Path::new(target).exists() {
            eprintln!("note: {target} is not installed here, its EACCES check is skipped");
            continue;
        }
        tried += 1;
        let out = run(&job("/usr/bin/env", &[target, "--version"], shim_grant));
        assert!(!out.status.success(), "{target} ran");
        assert!(denied(&out), "{target}: {}", stderr(&out));
    }
    assert!(tried >= 1, "neither curl nor ssh is installed to check");

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let ssh = home.join(".ssh");
        if ssh.is_dir() {
            let out = run(&job("/bin/ls", &[ssh.to_str().unwrap()], shim_grant));
            assert!(!out.status.success(), "{}", stdout(&out));
            assert!(denied(&out), "{}", stderr(&out));
        } else {
            eprintln!("note: no ~/.ssh here, its EACCES check is skipped");
        }
    }
}

// ---- toolchain flags (X-c2) ----

/// A canonical project root with a copy of `/usr/bin/true` in it, and a
/// sibling `home/.ssh/id` the jail never grants.
/// It lives under the build's own tmp folder: a root under `/tmp` is a broad
/// place the helper refuses.
fn project_root() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let root = base.join("proj");
    fs::create_dir(&root).unwrap();
    fs::copy("/usr/bin/true", root.join("tool")).unwrap();
    fs::create_dir_all(base.join("home/.ssh")).unwrap();
    fs::write(base.join("home/.ssh/id"), "private\n").unwrap();
    (dir, root, base.join("home/.ssh/id"))
}

#[test]
fn an_rwx_root_runs_what_it_holds_and_keeps_ssh_unreadable() {
    if !jail_available() {
        return;
    }
    if probe_abi() < 3 {
        eprintln!("skipped: execute and truncate rights need ABI 3");
        return;
    }
    let (_dir, root, ssh) = project_root();
    let loader = loader_of(Path::new("/usr/bin/true")).unwrap();
    let tool_job = |tweak: &dyn Fn(&mut JailSpec)| {
        let mut j = job("/usr/bin/true", &[], tweak);
        j.program = root.join("tool");
        j.spec.rx = vec![loader.clone()];
        j
    };

    // The same folder as `rw` cannot be executed from (R29) ...
    let out = run(&tool_job(&|s| s.rw.push(root.clone())));
    assert!(!out.status.success() && denied(&out), "{}", stderr(&out));
    // ... as `rwx` it can, and it stays writable.
    let out = run(&tool_job(&|s| s.rwx.push(root.clone())));
    assert!(out.status.success(), "{}", stderr(&out));
    let made = root.join("made");
    let out = run(&job("/usr/bin/touch", &[made.to_str().unwrap()], |s| {
        s.rwx.push(root.clone())
    }));
    assert!(out.status.success() && made.exists(), "{}", stderr(&out));

    let out = run(&job("/bin/cat", &[ssh.to_str().unwrap()], |s| {
        s.rwx.push(root.clone())
    }));
    assert!(denied(&out), "{}", stderr(&out));
    assert!(!stdout(&out).contains("private"));
}

#[test]
fn the_helper_refuses_two_rwx_roots_and_a_whole_file_system() {
    if !jail_available() {
        return;
    }
    let (_dir, root, _ssh) = project_root();
    let marker = root.join("marker");
    for rwx in [
        vec![root.clone(), root.join("tool")],
        vec![PathBuf::from("/")],
    ] {
        let out = run(&job("/usr/bin/touch", &[marker.to_str().unwrap()], |s| {
            s.rwx = rwx.clone()
        }));
        assert_eq!(out.status.code(), Some(125), "{rwx:?}: {}", stderr(&out));
        assert_jail_error(&out);
        assert!(!marker.exists(), "the program must not run");
    }
}

#[test]
fn an_open_net_bind_lets_the_program_listen_and_the_default_does_not() {
    if !jail_available() {
        return;
    }
    if probe_abi() < 4 {
        eprintln!("skipped: ABI below 4 has no TCP rules");
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let python = python.to_str().unwrap();
    let bind = "import socket\ntry:\n s=socket.socket();s.bind(('127.0.0.1',0));s.listen(1)\n print('LISTENING')\nexcept OSError as e:\n print('ERR',e.errno)\n";
    let out = run(&job(python, &["-S", "-c", bind], |_| {}));
    assert_eq!(stdout(&out).trim(), "ERR 13", "{}", stderr(&out));
    let out = run(&job(python, &["-S", "-c", bind], |s| {
        s.net_bind = NetBind::Open
    }));
    assert_eq!(stdout(&out).trim(), "LISTENING", "{}", stderr(&out));
}

#[test]
fn the_toolchain_rlimits_are_set_before_the_program_runs() {
    if !jail_available() {
        return;
    }
    let script = "ulimit -c; ulimit -f; ulimit -t";
    let out = run(&job("/bin/sh", &["-c", script], |s| {
        s.rlimits = Rlimits::Toolchain
    }));
    assert!(out.status.success(), "{}", stderr(&out));
    let lines: Vec<_> = stdout(&out).lines().map(str::to_owned).collect();
    // `ulimit -f` counts 512-byte blocks in dash and 1024-byte ones in bash.
    let fsize = ["8388608", "4194304"];
    assert!(
        lines.len() == 3
            && lines[0] == "0"
            && fsize.contains(&lines[1].as_str())
            && lines[2] == "1200",
        "{lines:?}"
    );
}

#[test]
fn a_lower_parent_hard_limit_is_kept_not_an_error() {
    use std::os::unix::process::CommandExt;

    if !jail_available() {
        return;
    }
    let mut spec_job = job("/bin/sh", &["-c", "ulimit -f"], |s| {
        s.rlimits = Rlimits::Toolchain
    });
    spec_job.min_abi = None;
    let mut command = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
    command
        .args(spec_job.render())
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    // SAFETY: the closure only calls setrlimit, which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            let lower = libc::rlimit {
                rlim_cur: 1 << 20,
                rlim_max: 1 << 20,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &lower) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = command.output().expect("the helper starts");
    assert!(out.status.success(), "{}", stderr(&out));
    // 1 MiB in 512-byte (dash) or 1024-byte (bash) blocks: the lower bound wins.
    let said = stdout(&out);
    assert!(["2048", "1024"].contains(&said.trim()), "{said:?}");
}

#[test]
fn the_helper_refuses_a_symlinked_or_a_broad_rwx_root() {
    use std::os::unix::fs::symlink;

    if !jail_available() {
        return;
    }
    let (dir, root, _ssh) = project_root();
    let link = fs::canonicalize(dir.path()).unwrap().join("link");
    symlink(&root, &link).unwrap();
    let marker = root.join("marker");
    let mut roots = vec![link.clone(), PathBuf::from("/usr"), PathBuf::from("/home")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        roots.push(home);
    }
    for rwx in roots {
        let out = run(&job("/usr/bin/touch", &[marker.to_str().unwrap()], |s| {
            s.rwx = vec![rwx.clone()]
        }));
        assert_eq!(out.status.code(), Some(125), "{rwx:?}: {}", stderr(&out));
        assert_jail_error(&out);
        assert!(!marker.exists(), "the program must not run for {rwx:?}");
    }
    // The real path of the same root runs.
    let out = run(&job("/usr/bin/touch", &[marker.to_str().unwrap()], |s| {
        s.rwx = vec![root.clone()]
    }));
    assert!(out.status.success() && marker.exists(), "{}", stderr(&out));
}

#[test]
fn arg0_is_the_name_the_program_runs_as_not_its_path() {
    if !jail_available() {
        return;
    }
    // What a rustup proxy relies on: it picks its role from `argv[0]`.
    let mut named = job(
        "/bin/bash",
        &[
            "-c",
            "read -r -d '' first </proc/$$/cmdline; echo \"$first\"",
        ],
        |s| s.ro.push(PathBuf::from("/proc")),
    );
    let out = run(&named);
    assert_eq!(stdout(&out).trim(), named.program.to_str().unwrap());
    named.arg0 = Some(OsString::from("cargo"));
    let out = run(&named);
    assert_eq!(stdout(&out).trim(), "cargo", "{}", stderr(&out));
}

#[test]
fn a_git_commit_in_the_real_jail_cannot_write_outside_its_grants() {
    use lazarobox_shell::{
        core::ai::tools::git as pure,
        runtime::tools::{
            git::{Ctx, open, run as git_run},
            runner::Unreported,
        },
    };
    use std::os::unix::fs::PermissionsExt;

    if !jail_available() {
        return;
    }
    let Some(git) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|d| d.join("git"))
            .find_map(|c| fs::canonicalize(c).ok())
    }) else {
        eprintln!("skipped: git is not installed");
        return;
    };
    let Some(home) = std::env::var_os("HOME").and_then(|h| fs::canonicalize(h).ok()) else {
        eprintln!("skipped: $HOME is not usable");
        return;
    };
    // A root under $HOME (a root in /tmp is refused as broad).
    let Ok(dir) = tempfile::tempdir_in(&home) else {
        eprintln!("skipped: $HOME is not writable");
        return;
    };
    let base = fs::canonicalize(dir.path()).unwrap();
    let root = base.join("proj");
    fs::create_dir(&root).unwrap();
    let sh = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    };
    sh(&["init", "-q"]);
    sh(&["config", "user.name", "Repo Dev"]);
    sh(&["config", "user.email", "dev@example.com"]);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "first"]);

    // A pre-commit hook that writes inside the root (allowed) and next to it,
    // outside every grant (denied by Landlock).
    let outside = base.join("outside");
    let inside = root.join("inside");
    let hook = root.join(".git/hooks/pre-commit");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho ok > {}\necho leak > {} 2>/dev/null\nexit 0\n",
            inside.display(),
            outside.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("a.txt"), "two\n").unwrap();

    let ctx = Ctx {
        helper: canon(env!("CARGO_BIN_EXE_lazarobox-shell")),
        git,
        home,
        root: root.clone(),
        scratch_parent: base.join("tmp"),
        timeout: std::time::Duration::from_secs(60),
        unreported: Unreported::default(),
    };
    let read = |name: &str| std::env::var_os(name);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let opened = open(&ctx, &read).await.expect("preflight");
        let add = pure::add_argvs(&opened.dir, &["a.txt".to_owned()])[0].clone();
        let added = git_run(&ctx, &opened, add, false, &read).await.unwrap();
        assert_eq!(
            added.done.ended.exit,
            Some(0),
            "{}",
            added.done.capture.text()
        );
        let who = opened.identity.clone().unwrap();
        let commit = pure::commit_argv(&opened.dir, &who, "second").unwrap();
        let ran = git_run(&ctx, &opened, commit, false, &read).await.unwrap();
        assert_eq!(ran.done.ended.exit, Some(0), "{}", ran.done.capture.text());
    });
    assert!(
        inside.exists(),
        "the hook ran in the jail and may write the root"
    );
    assert!(
        !outside.exists(),
        "a write outside the grants must be denied"
    );
    let log = Command::new("git")
        .args(["log", "-1", "--format=%s"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "second");
}

/// Runs the helper with a status pipe as descriptor 3, like `run_jailed`, and
/// returns the output and what came back on the pipe.
fn run_with_status(job: &JailArgs) -> (Output, String) {
    use std::io::Read;
    use std::os::{fd::AsRawFd, unix::process::CommandExt};

    let (mut reader, writer) = std::io::pipe().unwrap();
    let fd = writer.as_raw_fd();
    let mut command = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
    command
        .args(job.render())
        .env(STATUS_FD_VAR, STATUS_FD.to_string())
        .stdin(Stdio::null());
    // SAFETY: only `dup2` runs between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(fd, STATUS_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = command.output().expect("the helper starts");
    drop(command);
    drop(writer);
    let mut said = String::new();
    reader.read_to_string(&mut said).unwrap();
    (out, said)
}

#[test]
fn a_helper_that_cannot_apply_the_rules_says_so_on_the_status_pipe() {
    if !jail_available() {
        return;
    }
    let mut j = job("/usr/bin/true", &[], |_| {});
    j.min_abi = Some(99);
    let (out, said) = run_with_status(&j);
    assert_eq!(out.status.code(), Some(125));
    assert!(said.starts_with(NOT_ENFORCED_MARKER), "{said:?}");
}

// The program must not be able to write there: the helper closes the pipe on
// exec, so a program that tries (and prints the marker) leaves it empty.
#[test]
fn the_program_it_runs_cannot_write_on_the_status_pipe() {
    if !jail_available() {
        return;
    }
    let script = format!(
        "echo '{NOT_ENFORCED_MARKER}: x' >&{STATUS_FD}; echo \"$LAZAROBOX_JAIL_STATUS_FD\""
    );
    let (out, said) = run_with_status(&job("/bin/sh", &["-c", &script], |_| {}));
    assert_eq!(said, "", "{}", stderr(&out));
    assert!(
        denied(&out) || stderr(&out).contains("Bad file descriptor"),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        stdout(&out).trim(),
        "",
        "the variable must not reach the program"
    );
}

/// A self-contained python3 on this machine (uv or pyenv), as the PATH lookup
/// gives it: canonical.
fn self_contained_python() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let places = [".local/share/uv/python", ".pyenv/versions"];
    let installs = places
        .iter()
        .filter_map(|place| fs::read_dir(home.join(place)).ok())
        .flatten()
        .flatten();
    installs
        .filter_map(|install| fs::read_dir(install.path().join("bin")).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.strip_prefix("python3.")
                .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        })
        .find_map(|path| fs::canonicalize(path).ok())
}

// #794: a self-contained python3 starts in the real toolchain jail with only
// its own folder granted, and does not without it.
#[test]
fn a_self_contained_python3_reads_its_stdlib_in_the_toolchain_jail() {
    use lazarobox_shell::core::ai::{
        toolchain::{Layout, Vars, toolchain_spec},
        tools::allow::Program,
    };

    if !jail_available() {
        return;
    }
    let Some(python) = self_contained_python() else {
        eprintln!("skipped: no uv or pyenv python3 on this machine");
        return;
    };
    let (dir, root, _ssh) = project_root();
    let tmp = fs::canonicalize(dir.path()).unwrap().join("tmp");
    fs::create_dir(&tmp).unwrap();
    let layout = Layout {
        tool: Program::Python3,
        home: canon(&std::env::var("HOME").unwrap()),
        root,
        program: python.clone(),
        tmp,
        vars: Vars::default(),
        started: Vec::new(),
    };
    let spec = toolchain_spec(&layout, &|p| fs::canonicalize(p).ok()).expect("a spec");
    let prefix = python.parent().unwrap().parent().unwrap().to_path_buf();
    assert!(spec.rx.contains(&prefix), "{:?}", spec.rx);
    let script = "import json, os; print('stdlib ok')";
    let python_job = |spec: JailSpec| JailArgs {
        min_abi: None,
        arg0: None,
        spec,
        program: python.clone(),
        argv: ["-I", "-c", script].map(OsString::from).to_vec(),
    };
    let out = run(&python_job(spec.clone()));
    assert!(out.status.success(), "{python:?}: {}", stderr(&out));
    assert_eq!(stdout(&out).trim(), "stdlib ok");

    let mut without = spec;
    without.rx.retain(|rx| *rx != prefix);
    let out = run(&python_job(without));
    assert!(
        !out.status.success(),
        "{python:?} ran with no grant on its folder"
    );
}

/// The text the helper prints when it could not set up the private `/proc`
/// (no user namespaces, or AppArmor's `apparmor_restrict_unprivileged_userns`).
const PRIVATE_PROC_MARKER: &str = "a private /proc could not be set up";

/// Whether the helper's refusal is the machine's: no user namespaces, or
/// AppArmor's `apparmor_restrict_unprivileged_userns` (the namespace exists
/// but the id maps cannot be written). A `subset=pid` mount error, the root
/// refusal or anything else is a bug and never a reason to skip.
fn is_userns_cause(stderr: &str) -> bool {
    stderr.contains(PRIVATE_PROC_MARKER)
        && (stderr.contains("no user namespace")
            || ["setgroups", "uid_map", "gid_map"].iter().any(|f| {
                stderr.contains(&format!("/proc/self/{f}: "))
                    && ["Operation not permitted", "Permission denied"]
                        .iter()
                        .any(|why| stderr.contains(why))
            }))
}

/// Whether this machine lets an unprivileged process make a PID namespace:
/// a trivial private-proc job either runs or fails for a user-namespace cause.
/// Prints why when it skips. With `LAZAROBOX_REQUIRE_PRIVATE_PROC=1` (set in
/// a CI job whose runner allows unprivileged user namespaces) a failure
/// panics instead of skipping.
fn private_proc_available() -> bool {
    if !jail_available() {
        return false;
    }
    let out = run(&job("/bin/true", &[], |spec| spec.private_proc = true));
    if out.status.success() {
        return true;
    }
    let text = stderr(&out);
    assert!(is_userns_cause(&text), "an unexpected failure: {text}");
    assert!(
        std::env::var_os("LAZAROBOX_REQUIRE_PRIVATE_PROC").is_none_or(|v| v != "1"),
        "LAZAROBOX_REQUIRE_PRIVATE_PROC=1 but this system has no private /proc: {text}"
    );
    eprintln!("skipped: no private /proc here: {text}");
    false
}

#[test]
fn only_a_user_namespace_failure_may_skip_the_private_proc_tests() {
    let m = PRIVATE_PROC_MARKER;
    assert!(is_userns_cause(&format!("{m}: no user namespace (EPERM)")));
    assert!(is_userns_cause(&format!(
        "{m}: /proc/self/uid_map: Operation not permitted (os error 1)"
    )));
    // What the GitHub runners print: AppArmor refuses the write with EACCES.
    assert!(is_userns_cause(&format!(
        "{m}: /proc/self/setgroups: Permission denied (os error 13)"
    )));
    assert!(!is_userns_cause(&format!(
        "{m}: proc (subset=pid needs Linux 5.8): EINVAL"
    )));
    assert!(!is_userns_cause(&format!(
        "{m}: refused for root, whose capabilities would be kept"
    )));
    assert!(!is_userns_cause("some other failure"));
}

/// A python that lists the numeric folders of `/proc` and tries to read the
/// environment of process `argv[1]` (a process of the host).
const PROC_PROBE: &str = "import os,sys\nprint('PIDS',sorted(int(n) for n in os.listdir('/proc') if n.isdigit()))\ntry:\n open('/proc/%s/environ'%sys.argv[1]).read()\n print('READ')\nexcept OSError as e:\n print('ERR',e.errno)\n";

#[test]
fn a_private_proc_shows_only_the_programs_own_processes_and_hides_the_hosts() {
    if !jail_available() {
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let python = python.to_str().unwrap();
    if !private_proc_available() {
        return;
    }
    let me = std::process::id().to_string();
    let with = |private: bool| {
        run(&job(python, &["-S", "-c", PROC_PROBE, &me], |spec| {
            spec.ro.push(PathBuf::from("/proc"));
            spec.private_proc = private;
        }))
    };
    let host = with(false);
    if !stdout(&host).contains(&me) {
        eprintln!(
            "skipped: the host /proc is not readable here: {}",
            stderr(&host)
        );
        return;
    }
    let out = with(true);
    let text = stdout(&out);
    // The helper's own PID 1, and the program.
    assert!(text.starts_with("PIDS [1, 2]"), "{text} {}", stderr(&out));
    assert!(
        text.contains("ERR 2"),
        "the host's process is not there: {text}"
    );
}

#[test]
fn a_private_proc_keeps_the_exit_status_of_the_program() {
    if !private_proc_available() {
        return;
    }
    let out = run(&job("/bin/sh", &["-c", "exit 7"], |spec| {
        spec.private_proc = true;
    }));
    assert_eq!(out.status.code(), Some(7), "{}", stderr(&out));
}

#[test]
fn a_private_proc_ends_when_its_helper_is_killed() {
    if !private_proc_available() {
        return;
    }
    let sleeper = job("/bin/sleep", &["30"], |spec| spec.private_proc = true);
    let mut child = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
        .args(sleeper.render())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the helper starts");
    std::thread::sleep(std::time::Duration::from_millis(800));
    let pid = child.id();
    let kids =
        || fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    let kid = kids();
    if kid.trim().is_empty() {
        eprintln!("skipped: no private proc here");
        let _ = child.kill();
        let _ = child.wait();
        return;
    }
    child.kill().unwrap();
    let _ = child.wait();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let gone = kid
        .split_whitespace()
        .all(|k| !Path::new(&format!("/proc/{k}")).exists());
    assert!(gone, "the program outlived its helper: {kid}");
}

#[test]
fn an_ephemeral_bind_allows_port_zero_and_refuses_a_chosen_port() {
    if !jail_available() || probe_abi() < 4 {
        eprintln!("skipped: no TCP rules here");
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let python = python.to_str().unwrap();
    let probe = "import socket,sys\nfor port in (0, 45817):\n try:\n  socket.socket().bind(('127.0.0.1',port)); print(port,'BOUND')\n except OSError as e: print(port,'ERR',e.errno)\n";
    let out = run(&job(python, &["-S", "-c", probe], |spec| {
        spec.net_bind = NetBind::Ephemeral;
    }));
    assert_eq!(
        stdout(&out).lines().collect::<Vec<_>>(),
        ["0 BOUND", "45817 ERR 13"],
        "{}",
        stderr(&out)
    );
}

#[test]
fn a_private_proc_hides_the_host_wide_files_of_proc() {
    if !private_proc_available() {
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let python = python.to_str().unwrap();
    let probe = "import os\nfor n in ('sys','cmdline','modules','sysvipc','locks','cpuinfo','meminfo','stat','self'):\n print(n, os.path.exists('/proc/'+n))\n";
    let out = run(&job(python, &["-S", "-c", probe], |spec| {
        spec.ro.push(PathBuf::from("/proc"));
        spec.private_proc = true;
    }));
    assert_eq!(
        stdout(&out).lines().collect::<Vec<_>>(),
        [
            "sys False",
            "cmdline False",
            "modules False",
            "sysvipc False",
            "locks False",
            "cpuinfo False",
            "meminfo False",
            "stat False",
            "self True"
        ],
        "{}",
        stderr(&out)
    );
}

#[test]
fn a_helper_that_cannot_make_the_namespace_refuses_with_exit_125_and_the_marker() {
    if !jail_available() {
        return;
    }
    // Root inside a fresh user namespace is the one case that must be refused
    // on every machine: its capabilities would stay in the PID namespace.
    let Ok(unshare) = Command::new("unshare")
        .args(["-Ur", "true"])
        .stderr(Stdio::null())
        .status()
    else {
        eprintln!("skipped: unshare is not installed");
        return;
    };
    if !unshare.success() {
        eprintln!("skipped: no user namespaces here");
        return;
    }
    let sleeper = job("/bin/true", &[], |spec| spec.private_proc = true);
    let out = Command::new("unshare")
        .args(["-Ur", env!("CARGO_BIN_EXE_lazarobox-shell")])
        .args(sleeper.render())
        .stdin(Stdio::null())
        .output()
        .expect("unshare starts");
    assert_eq!(out.status.code(), Some(125), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(PRIVATE_PROC_MARKER),
        "{}",
        stderr(&out)
    );
    assert!(stderr(&out).contains("root"), "{}", stderr(&out));
}

#[test]
fn an_ephemeral_bind_can_listen_after_binding_port_zero() {
    if !jail_available() || probe_abi() < 4 {
        eprintln!("skipped: no TCP rules here");
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let python = python.to_str().unwrap();
    let probe = "import socket\ns=socket.socket(); s.bind(('127.0.0.1',0)); s.listen(); print('LISTEN', s.getsockname()[1] > 0)\n";
    let out = run(&job(python, &["-S", "-c", probe], |spec| {
        spec.net_bind = NetBind::Ephemeral;
    }));
    assert_eq!(stdout(&out).trim(), "LISTEN True", "{}", stderr(&out));
}

/// Starts the helper on a python that traps SIGTERM (prints `TERM`, exits 0)
/// or, with `trap` false, one that does not; sends SIGTERM to the helper.
fn term_the_helper(trap: bool) -> Option<(Option<i32>, String, std::time::Duration)> {
    let python = fs::canonicalize("/usr/bin/python3").ok()?;
    let python = python.to_str().unwrap();
    // Written with `os.write`: the signal can land while `print` still holds
    // stdout's buffer, and a handler that prints then dies of a reentrant call.
    let body = if trap {
        "import os,signal,time\ndef h(*a):\n os.write(1,b'TERM\\n'); os._exit(0)\nsignal.signal(signal.SIGTERM,h)\nos.write(1,b'READY\\n')\ntime.sleep(30)\n"
    } else {
        "import sys,time\nprint('READY',flush=True)\ntime.sleep(30)\n"
    };
    let spec = job(python, &["-S", "-c", body], |spec| spec.private_proc = true);
    let mut child = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
        .args(spec.render())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the helper starts");
    let mut ready = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(child.stdout.as_mut().unwrap()),
        &mut ready,
    )
    .ok();
    let started = std::time::Instant::now();
    // SAFETY: a plain signal to the helper this test just started.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let out = child.wait_with_output().unwrap();
    Some((
        out.status.code(),
        stdout(&out) + &String::from_utf8_lossy(&out.stderr),
        started.elapsed(),
    ))
}

#[test]
fn a_sigterm_to_the_helper_reaches_the_program_inside_the_namespace() {
    if !private_proc_available() {
        return;
    }
    let Some((code, out, _)) = term_the_helper(true) else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("TERM"), "the handler did not run: {out}");
}

#[test]
fn a_sigterm_the_program_ignores_ends_it_with_a_kill_after_a_short_grace() {
    if !private_proc_available() {
        return;
    }
    let Some((code, _, took)) = term_the_helper(false) else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    assert_ne!(code, Some(0));
    assert!(took < std::time::Duration::from_secs(6), "{took:?}");
}

/// The bits of one signal set of `/proc/<pid>/status`, by its field name.
fn signal_set(pid: libc::pid_t, field: &str) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix(field));
    u64::from_str_radix(line.expect(field).trim(), 16).unwrap()
}

fn wait_for_stop(pid: libc::pid_t) -> libc::c_int {
    let mut status = 0;
    // SAFETY: `status` is a valid int that outlives the call.
    let got = unsafe { libc::waitpid(pid, &mut status, libc::__WALL) };
    assert_eq!(got, pid, "{}", std::io::Error::last_os_error());
    assert!(libc::WIFSTOPPED(status), "not stopped: {status:#x}");
    status
}

fn trace(request: libc::c_uint, pid: libc::pid_t, data: usize) {
    // SAFETY: these requests take no address and a plain value as data.
    let done = unsafe { libc::ptrace(request, pid, 0usize, data) };
    assert_eq!(
        done,
        0,
        "ptrace {request}: {}",
        std::io::Error::last_os_error()
    );
}

// The signal is sent while the helper is held right after its fork, the moment
// a loaded machine may leave it in: it must not arrive before it is caught.
#[test]
fn a_signal_right_after_the_fork_waits_for_the_helpers_handler() {
    if !private_proc_available() {
        return;
    }
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        signal_right_after_the_fork(signal);
    }
}

fn signal_right_after_the_fork(signal: libc::c_int) {
    use std::os::unix::process::CommandExt;

    let spec = job("/bin/true", &[], |spec| spec.private_proc = true);
    let mut command = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
    command
        .args(spec.render())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `ptrace` is a plain system call.
    unsafe {
        command.pre_exec(|| match libc::ptrace(libc::PTRACE_TRACEME) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        });
    }
    let mut helper = command.spawn().expect("the helper starts");
    let pid = helper.id() as libc::pid_t;
    // It stops at its exec.
    wait_for_stop(pid);
    let options = libc::PTRACE_O_TRACEFORK | libc::PTRACE_O_EXITKILL;
    trace(libc::PTRACE_SETOPTIONS, pid, options as usize);
    trace(libc::PTRACE_CONT, pid, 0);
    let status = wait_for_stop(pid);
    assert_eq!(status >> 16, libc::PTRACE_EVENT_FORK, "{status:#x}");
    let mut child: libc::c_ulong = 0;
    // SAFETY: the data points to an integer that outlives the call.
    let done = unsafe { libc::ptrace(libc::PTRACE_GETEVENTMSG, pid, 0usize, &mut child) };
    assert_eq!(done, 0);
    let child = child as libc::pid_t;
    wait_for_stop(child);
    // SAFETY: a plain signal to the helper this test started.
    unsafe { libc::kill(pid, signal) };
    trace(libc::PTRACE_DETACH, child, 0);
    trace(libc::PTRACE_CONT, pid, 0);
    // The next stops are the signals about to be delivered to it.
    loop {
        let sig = libc::WSTOPSIG(wait_for_stop(pid));
        if sig == signal {
            break;
        }
        trace(libc::PTRACE_CONT, pid, sig as usize);
    }
    let caught = signal_set(pid, "SigCgt:") & (1 << (signal - 1)) != 0;
    trace(libc::PTRACE_DETACH, pid, signal as usize);
    helper.wait().unwrap();
    assert!(
        caught,
        "signal {signal} reaches the helper before its handler"
    );
}

// What the helper does to its own signals is not handed to the program.
#[test]
fn the_program_in_the_namespace_gets_the_signals_the_helper_was_given() {
    use std::os::unix::process::CommandExt;

    if !private_proc_available() {
        return;
    }
    let Some(python) = fs::canonicalize("/usr/bin/python3").ok() else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    let body = "import signal\n\
        print(sorted(int(s) for s in signal.pthread_sigmask(signal.SIG_BLOCK, [])))\n\
        print([signal.getsignal(s) == signal.SIG_DFL for s in (signal.SIGTERM, signal.SIGHUP)])\n";
    let spec = job(python.to_str().unwrap(), &["-S", "-c", body], |spec| {
        spec.private_proc = true;
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
    command.args(spec.render()).stdin(Stdio::null());
    // SAFETY: the set is initialized before it is used; only async-signal-safe
    // calls run.
    unsafe {
        command.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGUSR2);
            libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
    let out = command.output().expect("the helper starts");
    assert_eq!(
        stdout(&out),
        format!("[{}]\n[True, True]\n", libc::SIGUSR2),
        "{}",
        stderr(&out)
    );
}

// `run_command` starts the helper with `fchdir` on the folder it holds open:
// the jail keeps that folder, and its rules apply there as anywhere below the
// root, also when the folder was renamed meanwhile.
#[test]
fn a_folder_entered_by_descriptor_is_kept_through_the_jail() {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    if !jail_available() {
        return;
    }
    // Not under `/tmp`, which the toolchain rules refuse as a project.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = fs::canonicalize(dir.path()).unwrap().join("project");
    let (sub, moved) = (root.join("sub"), root.join("moved"));
    fs::create_dir_all(&sub).unwrap();
    let held = fs::File::open(&sub).unwrap();
    fs::rename(&sub, &moved).unwrap();
    fs::create_dir(&sub).unwrap();
    let args = job("/usr/bin/touch", &["here"], |spec| {
        spec.rwx = vec![root.clone()];
    });
    let fd = held.as_raw_fd();
    let mut command = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
    command.args(args.render()).stdin(Stdio::null());
    // SAFETY: only `fchdir` runs between fork and exec.
    unsafe {
        command.pre_exec(move || match libc::fchdir(fd) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        });
    }
    let out = command.output().expect("the helper starts");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(moved.join("here").exists());
    assert!(!sub.join("here").exists());
}

// ---- command containment: namespaces and a relaying init ----

/// A project outside `/tmp`, and the job that runs `/bin/sh -c script` in it
/// the way a command runs: contained, with `.git` locked.
struct Contained {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Contained {
    fn new() -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR").to_owned() + "/target").unwrap();
        let root = fs::canonicalize(dir.path()).unwrap().join("proj");
        fs::create_dir(&root).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ] {
            let done = Command::new("git")
                .args(args)
                .current_dir(&root)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .status()
                .unwrap();
            assert!(done.success(), "git {args:?}");
        }
        Self { _dir: dir, root }
    }

    fn job(&self, script: &str) -> JailArgs {
        let root = self.root.clone();
        let script = format!(
            "cd '{}' || exit 9; export PATH=/usr/bin:/bin GIT_CONFIG_GLOBAL=/dev/null; {script}",
            root.display()
        );
        job("/bin/sh", &["-c", &script], |spec| {
            spec.rx = ["/usr", "/bin", "/lib", "/lib64"]
                .into_iter()
                .filter(|p| Path::new(p).exists())
                .map(PathBuf::from)
                .collect();
            spec.ro = vec![PathBuf::from("/etc"), PathBuf::from("/proc/self")];
            spec.rw_files = vec![PathBuf::from("/dev/null")];
            spec.ro_files = ["/proc/cpuinfo", "/dev/urandom"]
                .map(PathBuf::from)
                .to_vec();
            spec.rwx = vec![root.clone()];
            spec.contain = true;
            spec.locked = vec![root.join(".git")];
        })
    }
}

#[test]
fn a_contained_command_is_not_pid_1_and_sees_only_its_own_processes() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let out = run(&project.job("echo $$; ls /proc | grep -c '^[0-9]'"));
    // Listing /proc is not granted, so only the pid line is certain.
    let pid = stdout(&out).lines().next().unwrap().to_owned();
    assert_ne!(pid, "1", "a PID 1 drops the signals it sends itself");
    assert!(pid.parse::<u32>().unwrap() < 10, "{pid}");
    let out = run(&project.job("kill -TERM $$; echo survived"));
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&out.status),
        Some(libc::SIGTERM),
        "{}",
        stdout(&out)
    );
    let out = run(&project.job("exit 7"));
    assert_eq!(out.status.code(), Some(7), "{}", stderr(&out));
    // The host-wide files the toolchain rules grant are still there.
    let out = run(&project.job("grep -c processor /proc/cpuinfo"));
    assert!(out.status.success(), "{}", stderr(&out));
    // A program may still read its own entry, as without containment.
    let out = run(&project.job("exec grep -c . /proc/self/status"));
    assert!(out.status.success(), "{}", stderr(&out));
}

#[test]
fn nothing_a_contained_command_started_outlives_it() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    // The escapee leaves the process group and holds a lock on a file while it
    // lives; the lock is free once it is gone.
    let out = run(&project.job(
        "setsid sh -c 'flock 9; touch held; exec sleep 300' 9>lock >/dev/null 2>&1 & \
         while [ ! -e held ]; do sleep 0.05; done; echo done",
    ));
    assert_eq!(stdout(&out), "done\n", "{}", stderr(&out));
    let free = Command::new("flock")
        .args(["-n", "-w", "0"])
        .arg(project.root.join("lock"))
        .arg("true")
        .status()
        .unwrap();
    assert!(free.success(), "the escapee still holds the lock");
}

#[test]
fn a_locked_git_cannot_be_written_moved_or_unmounted() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let git = project.root.join(".git");
    let config = fs::read(git.join("config")).unwrap();
    for script in [
        "echo x > .git/hooks/pre-commit",
        "git config core.hooksPath /x",
        "git commit -q --allow-empty -m second",
        "mv .git moved",
        "umount .git",
        "mount -o remount,rw .git",
        "unshare -Urm sh -c 'umount .git || mount -o remount,bind,rw .git; echo x > .git/hooks/pre-commit'",
        "rm -rf .git/hooks",
    ] {
        let out = run(&project.job(script));
        assert!(!out.status.success(), "{script}: {}", stdout(&out));
    }
    assert_eq!(fs::read(git.join("config")).unwrap(), config);
    assert!(!git.join("hooks/pre-commit").exists());
    assert!(git.join("hooks").is_dir());
    assert!(!project.root.join("moved").exists());
}

#[test]
fn a_locked_git_still_reads_and_the_project_stays_writable() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let out = run(&project.job(
        "git status --short && git log --oneline && echo built > out.txt && \
         mkdir sub && cd sub && git init -q && git -c user.email=t@e -c user.name=t \
         commit -q --allow-empty -m nested && echo ok",
    ));
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("first"), "{}", stdout(&out));
    assert!(stdout(&out).ends_with("ok\n"), "{}", stdout(&out));
    assert_eq!(fs::read(project.root.join("out.txt")).unwrap(), b"built\n");
}

// A linked worktree and a submodule root keep a `.git` FILE: it says where the
// git folder is, so rewriting it would plant another one.
#[test]
fn a_locked_git_file_cannot_be_rewritten_or_replaced() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    fs::rename(project.root.join(".git"), project.root.join("real")).unwrap();
    fs::write(project.root.join(".git"), "gitdir: real\n").unwrap();
    for script in ["echo 'gitdir: evil' > .git", "mv .git moved", "rm -f .git"] {
        let out = run(&project.job(script));
        assert!(!out.status.success(), "{script}");
    }
    assert_eq!(
        fs::read(project.root.join(".git")).unwrap(),
        b"gitdir: real\n"
    );
}

#[test]
fn a_lock_that_cannot_be_applied_refuses_to_run() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let mut j = project.job("echo ran > ran");
    j.spec.locked = vec![project.root.join("nothing")];
    let out = run(&j);
    assert_eq!(out.status.code(), Some(125));
    assert_jail_error(&out);
    // A lock without containment would be silently ignored: refused too.
    let mut j = project.job("echo ran > ran");
    j.spec.contain = false;
    let out = run(&j);
    assert_eq!(out.status.code(), Some(125));
    assert!(!project.root.join("ran").exists());
}

// A link would lock what it leads to and leave the link to be replaced.
#[test]
fn a_lock_on_a_link_or_through_one_refuses_to_run() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let root = &project.root;
    std::os::unix::fs::symlink(root.join(".git"), root.join("link")).unwrap();
    for path in [root.join("link"), root.join("link/hooks")] {
        let mut j = project.job("echo ran > ran");
        j.spec.locked = vec![path.clone()];
        let out = run(&j);
        assert_eq!(out.status.code(), Some(125), "{}", path.display());
        assert_jail_error(&out);
    }
    assert!(!root.join("ran").exists());
}

/// Starts `job` in its own process group, waits until the program says it has
/// cut itself loose (it holds a lock on `lock` for as long as it lives), runs
/// `end` on the helper and says whether the lock came free.
fn escapee_dies(private: bool, end: impl FnOnce(libc::pid_t)) -> bool {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR").to_owned() + "/target").unwrap();
    let lock = dir.path().join("lock");
    // PR_SET_PDEATHSIG (1) off, a session of its own, the lock, a long sleep.
    let body = "import ctypes,fcntl,os,sys,time\n\
        ctypes.CDLL(None).prctl(1,0)\n\
        os.setsid()\n\
        f=open(sys.argv[1],'w'); fcntl.flock(f,fcntl.LOCK_EX)\n\
        print('loose',flush=True); time.sleep(60)";
    let target = lock.to_str().unwrap().to_owned();
    let python = "/usr/bin/python3";
    let job = job(python, &["-S", "-c", body, &target], |spec| {
        spec.rx = ["/usr", "/bin", "/lib", "/lib64"]
            .into_iter()
            .filter(|p| Path::new(p).exists())
            .map(PathBuf::from)
            .collect();
        spec.rw = vec![dir.path().to_path_buf()];
        spec.private_proc = private;
        spec.contain = !private;
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
        .args(job.render())
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the helper starts");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "loose\n");
    end(child.id() as libc::pid_t);
    let _ = child.wait();
    let free = || {
        Command::new("flock")
            .args(["-n", target.as_str(), "true"])
            .status()
            .unwrap()
            .success()
    };
    (0..100).any(|_| {
        free() || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            false
        }
    })
}

// What cancel, the time limit and the watcher of a killed lazarobox do: the
// process group is killed. A program that left the group and dropped its
// parent-death signal must go with the namespace.
#[test]
fn a_program_that_left_the_group_dies_when_the_group_is_killed() {
    if !private_proc_available() || !Path::new("/usr/bin/python3").exists() {
        return;
    }
    for private in [true, false] {
        // SAFETY: the group of a helper this test just started.
        let died = escapee_dies(private, |helper| unsafe {
            libc::killpg(helper, libc::SIGKILL);
        });
        assert!(died, "private_proc {private}");
    }
}

#[test]
fn a_program_that_left_the_group_dies_when_the_helper_alone_is_killed() {
    if !private_proc_available() || !Path::new("/usr/bin/python3").exists() {
        return;
    }
    for private in [true, false] {
        // SAFETY: a helper this test just started.
        let died = escapee_dies(private, |helper| unsafe {
            libc::kill(helper, libc::SIGKILL);
        });
        assert!(died, "private_proc {private}");
    }
}

// A git folder deeper in the project: renaming a folder above it and putting
// another there would have git, outside the jail, run what was planted.
#[test]
fn the_folders_above_a_locked_one_cannot_be_renamed() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let deep = project.root.join("vendor/deep/real.git");
    fs::create_dir_all(&deep).unwrap();
    let mut job = project.job(
        "mv vendor/deep moved || echo kept; mv vendor moved || echo kept; \
         echo x > vendor/deep/free && cat vendor/deep/free; \
         cd vendor/deep && { echo y > real.git/no || echo locked; }",
    );
    job.spec.locked.push(deep.clone());
    let out = run(&job);
    assert_eq!(stdout(&out), "kept\nkept\nx\nlocked\n", "{}", stderr(&out));
    assert!(!deep.join("no").exists());
}

// ---- the host's service sockets (slice 3) ----

/// Connects to each path given and says whether it could; sends nothing.
const CONNECT: &str = "import socket, sys\nfor p in sys.argv[1:]:\n    c = socket.socket(socket.AF_UNIX)\n    try:\n        c.connect(p); print('open')\n    except OSError:\n        print('closed')\n";

fn connect_script(paths: &[&Path]) -> String {
    let paths: Vec<String> = paths.iter().map(|p| format!("'{}'", p.display())).collect();
    format!("/usr/bin/python3 -I -c \"{CONNECT}\" {}", paths.join(" "))
}

fn python_available() -> bool {
    Path::new("/usr/bin/python3").exists()
}

// One socket in `/tmp`, hidden with the folder, and one elsewhere, covered
// because the system lists it.
#[test]
fn a_contained_command_cannot_reach_the_host_s_sockets() {
    if !private_proc_available() || !python_available() {
        return;
    }
    let project = Contained::new();
    let in_tmp = tempfile::tempdir().unwrap();
    let elsewhere = project.root.parent().unwrap().join("s");
    let paths = [in_tmp.path().join("s"), elsewhere];
    let _listening: Vec<_> = paths
        .iter()
        .map(|p| std::os::unix::net::UnixListener::bind(p).unwrap())
        .collect();
    let out = run(&project.job(&connect_script(&[&paths[0], &paths[1]])));
    assert_eq!(stdout(&out), "closed\nclosed\n", "{}", stderr(&out));
}

#[test]
fn a_contained_command_s_own_sockets_keep_working() {
    if !private_proc_available() || !python_available() {
        return;
    }
    let project = Contained::new();
    let script = "/usr/bin/python3 -I -c \"import socket\nfor name in ['own.sock', '\\0lazarobox-jail-test']:\n    s = socket.socket(socket.AF_UNIX); s.bind(name); s.listen(1)\n    c = socket.socket(socket.AF_UNIX); c.connect(name); print('open')\"";
    let out = run(&project.job(script));
    assert_eq!(stdout(&out), "open\nopen\n", "{}", stderr(&out));
}

#[test]
fn a_granted_path_inside_a_covered_folder_stays_where_it_was() {
    if !private_proc_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = fs::canonicalize(dir.path()).unwrap().join("data");
    fs::write(&file, "kept\n").unwrap();
    let project = Contained::new();
    let mut job = project.job(&format!("cat '{}'", file.display()));
    job.spec.ro_files.push(file);
    let out = run(&job);
    assert_eq!(stdout(&out), "kept\n", "{}", stderr(&out));
}

// Where the resolver's file lives under `/run`, names must still resolve.
#[test]
fn a_contained_command_still_reads_the_resolver_file() {
    if !private_proc_available() {
        return;
    }
    let Ok(real) = fs::canonicalize("/etc/resolv.conf") else {
        return;
    };
    let project = Contained::new();
    let mut job = project.job("cat /etc/resolv.conf");
    job.spec.ro_files.push(real);
    let out = run(&job);
    assert_eq!(
        stdout(&out),
        fs::read_to_string("/etc/resolv.conf").unwrap(),
        "{}",
        stderr(&out)
    );
}

// ---- the home, covered like `/run` and `/tmp` (S3-1) ----

/// [`run`] with `vars` in the helper's environment, as the runner's scrubbed
/// one carries `HOME` and `PATH`.
fn run_with(job: &JailArgs, vars: &[(&str, &Path)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
        .args(job.render())
        .envs(vars.iter().copied())
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("the helper starts")
}

// The system's table holds the name a socket was bound under: one renamed or
// linked afterwards (OpenSSH's ControlPath) is not there under its own. The
// host must not connect first, or the new name gets into the table.
#[test]
fn a_socket_the_table_names_otherwise_is_covered_with_the_home() {
    if !private_proc_available() || !python_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let ssh = home.join(".ssh");
    fs::create_dir(&ssh).unwrap();
    let (first, renamed, linked) = (ssh.join("tmp"), ssh.join("master"), ssh.join("link"));
    let _listening = std::os::unix::net::UnixListener::bind(&first).unwrap();
    fs::hard_link(&first, &linked).unwrap();
    fs::rename(&first, &renamed).unwrap();
    let job = project.job(&connect_script(&[&renamed, &linked]));
    let out = run_with(&job, &[("HOME", &home)]);
    assert_eq!(stdout(&out), "closed\nclosed\n", "{}", stderr(&out));
}

#[test]
fn the_home_keeps_only_what_was_granted_and_the_links_to_it() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    fs::create_dir_all(home.join("tool/bin")).unwrap();
    fs::write(home.join("tool/bin/data"), "kept\n").unwrap();
    fs::write(home.join("secret"), "x").unwrap();
    std::os::unix::fs::symlink("tool", home.join(".npm")).unwrap();
    // A link outside the home, as a version manager puts on the PATH.
    let shims = tempfile::tempdir().unwrap();
    let entry = shims.path().join("current");
    std::os::unix::fs::symlink(home.join("tool/bin"), &entry).unwrap();
    let script = format!(
        "[ -e '{h}/secret' ] || echo gone; cat '{h}/.npm/bin/data' '{e}/data'",
        h = home.display(),
        e = entry.display()
    );
    let mut job = project.job(&script);
    job.spec.ro.push(home.join("tool"));
    let path = PathBuf::from(format!("/usr/bin:{}", entry.display()));
    let out = run_with(&job, &[("HOME", &home), ("PATH", &path)]);
    assert_eq!(stdout(&out), "gone\nkept\nkept\n", "{}", stderr(&out));
}

#[test]
fn the_program_inherits_no_descriptor_of_the_helper_s_parent() {
    if !private_proc_available() {
        return;
    }
    let job = Contained::new();
    let args = job.job("( : <&9 ) 2>/dev/null && echo open || echo closed");
    let out = Command::new("/bin/sh")
        .args(["-c", "exec 9</dev/null; exec \"$0\" \"$@\""])
        .arg(env!("CARGO_BIN_EXE_lazarobox-shell"))
        .args(args.render())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(stdout(&out), "closed\n", "{}", stderr(&out));
}

// ---- what covering the home must not change (H-1, H-2, H-4) ----

/// A home next to the project, a granted version under it, a named tool and
/// an alias leading there, as `~/.local/bin` and a version manager have them.
fn home_with_links(project: &Contained) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let home = project.root.parent().unwrap().to_path_buf();
    let version = home.join("versions/v24.16.0");
    fs::create_dir_all(version.join("bin")).unwrap();
    let node = version.join("bin/node");
    fs::write(&node, "#!/bin/sh\necho mine\n").unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
    symlink("v24.16.0", home.join("versions/v24")).unwrap();
    fs::create_dir_all(home.join(".local/bin")).unwrap();
    symlink(&node, home.join(".local/bin/node")).unwrap();
    (home, version)
}

#[test]
fn a_named_tool_env_and_a_version_alias_still_lead_to_the_granted_version() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let (home, version) = home_with_links(&project);
    let bin = home.join(".local/bin");
    let script = format!(
        "export PATH={b}:/usr/bin:/bin; node; /usr/bin/env node; '{a}'",
        b = bin.display(),
        a = home.join("versions/v24/bin/node").display()
    );
    let mut job = project.job(&script);
    job.spec.rx.push(version);
    let path = PathBuf::from(format!("{}:/usr/bin", bin.display()));
    let out = run_with(&job, &[("HOME", &home), ("PATH", &path)]);
    assert_eq!(stdout(&out), "mine\nmine\nmine\n", "{}", stderr(&out));
}

// Tools look these up: gone, a registry or a workspace would be dropped
// without a word. They stay, and stay unreadable.
#[test]
fn a_tool_s_configuration_above_the_project_is_there_and_unreadable() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    fs::create_dir(home.join(".cargo")).unwrap();
    let names = [".cargo/config.toml", ".npmrc", "Cargo.toml", "package.json"];
    for name in names {
        fs::write(home.join(name), "token").unwrap();
    }
    let script: String = names
        .iter()
        .map(|name| {
            let file = home.join(name);
            let file = file.display();
            format!("[ -f '{file}' ] && ! cat '{file}' 2>/dev/null && echo kept;")
        })
        .collect();
    let out = run_with(&project.job(&script), &[("HOME", &home)]);
    assert_eq!(stdout(&out), "kept\n".repeat(4), "{}", stderr(&out));
}

#[test]
fn the_home_named_by_the_spec_is_covered_and_an_unknown_one_is_refused() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    fs::write(home.join("secret"), "x").unwrap();
    let script = format!("[ -e '{}/secret' ] || echo gone", home.display());
    let without = |job: &JailArgs| {
        Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
            .args(job.render())
            .env_remove("HOME")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let mut job = project.job(&script);
    let out = without(&job);
    assert_eq!(out.status.code(), Some(125), "{}", stderr(&out));
    job.spec.home = Some(home);
    let out = without(&job);
    assert_eq!(stdout(&out), "gone\n", "{}", stderr(&out));
}

// Dotfiles: `~/.cargo` a link, with a settings file in it. The link has to be
// there again, or the caches behind it are not found.
#[test]
fn a_settings_file_behind_a_link_leaves_the_link_and_what_is_granted() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let real = home.join("dotfiles/cargo");
    fs::create_dir_all(real.join("registry")).unwrap();
    fs::write(real.join("registry/data"), "cached\n").unwrap();
    fs::write(real.join("credentials.toml"), "token").unwrap();
    std::os::unix::fs::symlink(&real, home.join(".cargo")).unwrap();
    let at = home.join(".cargo");
    let script = format!(
        "cat '{a}/registry/data'; [ -f '{a}/credentials.toml' ] && \
         ! cat '{a}/credentials.toml' 2>/dev/null && echo kept",
        a = at.display()
    );
    let mut job = project.job(&script);
    job.spec.rw.push(real.join("registry"));
    let out = run_with(&job, &[("HOME", &home)]);
    assert_eq!(stdout(&out), "cached\nkept\n", "{}", stderr(&out));
}

// What stands for a settings file is not the file: nothing done to it reaches
// the user's.
#[test]
fn a_command_cannot_change_the_user_s_settings_files() {
    if !private_proc_available() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let cargo = home.join("elsewhere");
    fs::create_dir(&cargo).unwrap();
    let files = [
        home.join(".npmrc"),
        home.join("tox.ini"),
        home.join("setup.cfg"),
        cargo.join("config.toml"),
    ];
    for file in &files {
        fs::write(file, "token").unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let before: Vec<_> = files.iter().map(|f| fs::metadata(f).unwrap()).collect();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let script: String = files
        .iter()
        .map(|file| {
            let f = file.display();
            format!(
                "[ -f '{f}' ] && ! cat '{f}' 2>/dev/null && echo kept; \
                 chmod 644 '{f}' 2>/dev/null; touch '{f}' 2>/dev/null; "
            )
        })
        .collect();
    let out = run_with(
        &project.job(&script),
        &[("HOME", &home), ("CARGO_HOME", &cargo)],
    );
    assert_eq!(stdout(&out), "kept\n".repeat(4), "{}", stderr(&out));
    for (file, was) in files.iter().zip(before) {
        let is = fs::metadata(file).unwrap();
        assert_eq!(is.permissions(), was.permissions(), "{file:?}");
        assert_eq!(is.modified().unwrap(), was.modified().unwrap(), "{file:?}");
    }
}

#[test]
fn a_folder_too_full_to_search_for_links_is_said() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    for n in 0..4200 {
        fs::write(bin.join(format!("f{n}")), "").unwrap();
    }
    let path = PathBuf::from(format!("{}:/usr/bin", bin.display()));
    let out = run_with(&project.job("true"), &[("HOME", &home), ("PATH", &path)]);
    assert_eq!(
        stderr(&out).matches("more than 4096").count(),
        1,
        "{}",
        stderr(&out)
    );
}

// The real probe: a home that cannot be named is our failure, never the
// system's refusal.
#[test]
fn a_setup_that_fails_is_not_taken_for_a_refusal() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let mut job = project.job("echo ran");
    job.spec.home = Some(PathBuf::from("/nonexistent-home"));
    let out = run_with(&job, &[]);
    assert_eq!(out.status.code(), Some(125), "{}", stderr(&out));
    assert!(
        !stderr(&out).contains("refused by the system"),
        "{}",
        stderr(&out)
    );
    assert_eq!(stdout(&out), "");
}

// Through the real probe: a lock that cannot be applied (a link is never
// followed) is our failure, so nothing would run.
#[test]
fn a_lock_that_cannot_be_applied_fails_the_probe() {
    use lazarobox_shell::runtime::tools::runner::{Uncontained, containment};
    if !private_proc_available() || fs::read_link("/bin").is_err() {
        return;
    }
    let project = Contained::new();
    let helper = Path::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
    let mut spec = project.job("true").spec;
    spec.locked = vec![PathBuf::from("/bin")];
    let home = (OsString::from("HOME"), std::env::var_os("HOME").unwrap());
    let said = containment(helper, &spec, &[home], &project.root);
    assert!(matches!(said, Some(Uncontained::Failed(_))), "{said:?}");
}

// The whole path of `run_command`, with the real helper, from a project under
// the home the command's cover takes: the probe, then the run it stands for. A
// linked worktree locks a `.git` file there as well.
#[tokio::test]
async fn a_run_from_a_project_under_the_home_is_contained_end_to_end() {
    use lazarobox_shell::{
        core::ai::{
            toolchain::{Layout, Vars, toolchain_spec},
            tools::allow::Program,
        },
        runtime::tools::{locked, runner, scratch::Scratch},
    };
    use std::sync::Arc;

    if !private_proc_available() {
        return;
    }
    let home = canon(&std::env::var("HOME").unwrap());
    let repo = Contained::new();
    assert!(
        repo.root.starts_with(&home),
        "the build folder is outside the home"
    );
    let linked = repo.root.parent().unwrap().join("linked");
    let added = Command::new("git")
        .args(["worktree", "add", "-q"])
        .arg(&linked)
        .current_dir(&repo.root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(added.success());

    let helper = PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell"));
    let shell = fs::canonicalize("/bin/sh").unwrap();
    let home_var = (OsString::from("HOME"), home.clone().into_os_string());
    for root in [repo.root.clone(), linked] {
        let places = locked::places(&root);
        let scratch = Scratch::unique(&repo.root.parent().unwrap().join("run"), "run").unwrap();
        let layout = Layout {
            tool: Program::Npm,
            home: home.clone(),
            root: root.clone(),
            program: shell.clone(),
            tmp: scratch.path().to_path_buf(),
            vars: Vars::default(),
            started: Vec::new(),
        };
        let mut spec = toolchain_spec(&layout, &|p| fs::canonicalize(p).ok()).unwrap();
        spec.contain = true;
        spec.home = Some(home.clone());
        spec.locked = places.locked;
        assert_eq!(
            runner::containment(&helper, &spec, std::slice::from_ref(&home_var), &root),
            None,
            "{root:?}"
        );
        let job = runner::Job {
            helper: helper.clone(),
            spec,
            tool: Some(Program::Npm),
            program: shell.clone(),
            argv: [
                "-c",
                "echo x >.git/hooks/pre-commit || touch .git/x || echo locked",
            ]
            .map(OsString::from)
            .to_vec(),
            root: root.clone(),
            cwd: root.clone(),
            dir: Arc::new(fs::File::open(&root).unwrap().into()),
            scratch,
            timeout: std::time::Duration::from_secs(60),
            build_env: Vec::new(),
            unreported: runner::Unreported::default(),
        };
        let read = |name: &str| (name == "HOME").then(|| home.clone().into_os_string());
        let ran = runner::run_jailed(job, &read).await.unwrap();
        let said = ran.done.capture.text();
        assert!(said.ends_with("locked\n"), "{root:?}: {said}");
    }
}

// A limit the user set on the process is never the system refusing: with it,
// nothing may run without the containment.
#[test]
fn a_limit_of_the_process_is_a_failure_never_a_refusal() {
    use lazarobox_shell::runtime::tools::runner::{Uncontained, containment};
    use std::os::unix::fs::PermissionsExt;
    let prlimit = Path::new("/usr/bin/prlimit");
    if !private_proc_available() || !prlimit.exists() {
        return;
    }
    let project = Contained::new();
    let spec = project.job("true").spec;
    let home = (OsString::from("HOME"), std::env::var_os("HOME").unwrap());
    let real = env!("CARGO_BIN_EXE_lazarobox-shell");
    for limit in ["--nproc=1", "--nofile=4"] {
        let helper = project.root.join(format!("helper{limit}"));
        let script = format!("#!/bin/sh\nexec /usr/bin/prlimit {limit} '{real}' \"$@\"\n");
        fs::write(&helper, script).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        let said = containment(&helper, &spec, std::slice::from_ref(&home), &project.root);
        assert!(
            matches!(said, Some(Uncontained::Failed(_))),
            "{limit}: {said:?}"
        );
    }
}

// ---- private caches (slice 1) ----

#[test]
fn a_cache_is_the_project_s_own_at_the_same_path() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let base = project.root.parent().unwrap().to_path_buf();
    let (real, own) = (base.join("real"), base.join("own"));
    fs::create_dir(&real).unwrap();
    fs::create_dir(&own).unwrap();
    fs::write(real.join("theirs"), "x").unwrap();
    let mut job = project.job(&format!(
        "cd '{}' || exit 9; ls; echo y > mine && cat mine",
        real.display()
    ));
    job.spec.rw.push(real.clone());
    job.spec.cache_from.push(own.clone());
    job.spec.cache_onto.push(real.clone());
    job.spec.rx.push(PathBuf::from("/usr"));
    let out = run(&job);
    assert_eq!(stdout(&out), "y\n", "{}", stderr(&out));
    assert!(own.join("mine").is_file());
    assert!(!real.join("mine").exists());
}

#[test]
fn a_cache_that_cannot_be_mounted_runs_nothing() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let base = project.root.parent().unwrap().to_path_buf();
    let mut job = project.job("echo ran");
    job.spec.cache_from.push(base.join("missing"));
    job.spec.cache_onto.push(base.clone());
    let out = run(&job);
    assert_eq!(out.status.code(), Some(125));
    assert_eq!(stdout(&out), "");
    assert!(
        stderr(&out).contains("jail not enforced"),
        "{}",
        stderr(&out)
    );
}

// A cache the user does not have: the folder to mount on is made in the cover,
// never in the home itself.
#[test]
fn a_cache_that_does_not_exist_is_made_only_in_the_command_s_home() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let (cache, own) = (home.join(".cargo/registry"), home.join("own"));
    fs::create_dir(&own).unwrap();
    let mut job = project.job(&format!(
        "cd '{}' && echo y > mine && cat mine",
        cache.display()
    ));
    job.spec.home = Some(home.clone());
    job.spec.rw.push(cache.clone());
    job.spec.cache_from.push(own.clone());
    job.spec.cache_onto.push(cache.clone());
    job.spec.rx.push(PathBuf::from("/usr"));
    let out = run_with(&job, &[("HOME", &home)]);
    assert_eq!(stdout(&out), "y\n", "{}", stderr(&out));
    assert!(own.join("mine").is_file());
    assert!(!home.join(".cargo").exists());
}

#[test]
fn a_missing_cache_of_a_linked_cargo_home_is_reached_through_the_link() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let (real, own) = (home.join("data/cargo"), home.join("own"));
    fs::create_dir_all(&real).unwrap();
    fs::create_dir(&own).unwrap();
    std::os::unix::fs::symlink("data/cargo", home.join(".cargo")).unwrap();
    let cache = real.join("registry");
    let mut job = project.job(&format!(
        "cd '{}' && echo y > mine && cat mine",
        home.join(".cargo/registry").display()
    ));
    job.spec.home = Some(home.clone());
    job.spec.rw.push(cache.clone());
    job.spec.cache_from.push(own.clone());
    job.spec.cache_onto.push(cache.clone());
    job.spec.rx.push(PathBuf::from("/usr"));
    let out = run_with(&job, &[("HOME", &home)]);
    assert_eq!(stdout(&out), "y\n", "{}", stderr(&out));
    assert!(own.join("mine").is_file());
    assert!(!cache.exists());
}

#[test]
fn the_links_of_a_homebrew_prefix_in_the_home_still_lead_to_the_grant() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let home = project.root.parent().unwrap().to_path_buf();
    let keg = home.join(".linuxbrew/Cellar/ssl/3");
    fs::create_dir_all(&keg).unwrap();
    fs::write(keg.join("lib"), "library\n").unwrap();
    for folder in ["opt", "etc"] {
        let folder = home.join(".linuxbrew").join(folder);
        fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(&keg, folder.join("ssl@3")).unwrap();
    }
    let script = format!(
        "cat '{h}/.linuxbrew/opt/ssl@3/lib' '{h}/.linuxbrew/etc/ssl@3/lib'",
        h = home.display()
    );
    let mut job = project.job(&script);
    job.spec.rx.push(keg);
    let out = run_with(&job, &[("HOME", &home)]);
    assert_eq!(stdout(&out), "library\nlibrary\n", "{}", stderr(&out));
}

// pnpm 11 and later open a lock under `/tmp`, whatever `TMPDIR` says.
#[test]
fn pnpm_s_lock_folder_is_the_command_s_own_and_tmp_stays_closed() {
    if !private_proc_available() {
        return;
    }
    let project = Contained::new();
    let name = format!("lazarobox-test-{}", std::process::id());
    let script = format!(
        "d=/tmp/pnpm-store-operation-locks-$(id -u); echo x > $d/{name} && echo locked; \
         echo x > /tmp/{name} 2>/dev/null || echo closed"
    );
    let out = run_with(&project.job(&script), &[]);
    assert_eq!(stdout(&out), "locked\nclosed\n", "{}", stderr(&out));
    let own = fs::read_to_string("/proc/self/status").unwrap();
    let uid = own.lines().find_map(|l| l.strip_prefix("Uid:")).unwrap();
    let uid = uid.split_whitespace().next().unwrap();
    assert!(!Path::new(&format!("/tmp/pnpm-store-operation-locks-{uid}/{name}")).exists());
}

// Where the caches are the user's own (no namespaces), Go must not find a
// place for a toolchain it would later run outside.
#[tokio::test]
async fn a_shared_go_cache_takes_modules_and_no_toolchain() {
    use lazarobox_shell::core::ai::toolchain::{Layout, Vars, toolchain_spec_listed};
    use lazarobox_shell::core::ai::tools::allow::Program;
    use lazarobox_shell::runtime::jail::{list, resolve};
    use lazarobox_shell::runtime::tools::runner;
    use lazarobox_shell::runtime::tools::scratch::Scratch;
    use std::ffi::OsString;
    use std::sync::Arc;

    if !jail_available() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, root) = (base.join("home"), base.join("proj"));
    let download = home.join("go/pkg/mod/cache/download");
    fs::create_dir_all(download.join("github.com")).unwrap();
    fs::create_dir_all(&root).unwrap();
    let shell = fs::canonicalize("/bin/sh").unwrap();
    let scratch = Scratch::unique(&base.join("run"), "run").unwrap();
    let layout = Layout {
        tool: Program::Npm,
        home: home.clone(),
        root: root.clone(),
        program: shell.clone(),
        tmp: scratch.path().to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let spec = toolchain_spec_listed(&layout, &resolve, &list).unwrap();
    let script = format!(
        "cd '{}'; mkdir github.com/new && echo module; \
         mkdir -p golang.org/toolchain/@v || echo no-toolchain",
        download.display()
    );
    let job = runner::Job {
        helper: PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell")),
        spec,
        tool: Some(Program::Npm),
        program: shell,
        argv: ["-c", &script].map(OsString::from).to_vec(),
        root: root.clone(),
        cwd: root.clone(),
        dir: Arc::new(fs::File::open(&root).unwrap().into()),
        scratch,
        timeout: std::time::Duration::from_secs(60),
        build_env: Vec::new(),
        unreported: runner::Unreported::default(),
    };
    let read = |name: &str| (name == "HOME").then(|| home.clone().into_os_string());
    let ran = runner::run_jailed(job, &read).await.unwrap();
    let said = ran.done.capture.text();
    assert!(said.contains("module\n"), "{said}");
    assert!(said.ends_with("no-toolchain\n"), "{said}");
    assert!(!download.join("golang.org").exists(), "{said}");
}

/// #1142: since Go 1.24 a second `go run` on unchanged code runs the program
/// out of the build cache, which the jail lets be written and never executed.
#[test]
fn go_run_works_again_on_unchanged_code() {
    use lazarobox_shell::{
        core::ai::{
            toolchain::{Layout, Vars, env::scrub, toolchain_spec_listed},
            tools::allow::Program,
        },
        runtime::{
            jail::{list, resolve},
            tools::{
                runner::{Job, Unreported, containment, run_jailed},
                scratch::Scratch,
            },
        },
    };

    if !jail_available() {
        return;
    }
    let Some(go) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|d| d.join("go"))
            .find_map(|c| fs::canonicalize(c).ok())
    }) else {
        eprintln!("skipped: go is not installed");
        return;
    };
    // Not in `/tmp`: the sandbox refuses a project there.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = fs::canonicalize(dir.path()).unwrap().join("home");
    let root = home.join("proj");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(home.join(".cache/go-build")).unwrap();
    fs::write(root.join("go.mod"), "module lbx\n\ngo 1.21\n").unwrap();
    fs::write(
        root.join("main.go"),
        "package main\n\nfunc main() { println(\"ran\") }\n",
    )
    .unwrap();
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => std::env::var_os("PATH"),
        _ => None,
    };
    let helper = canon(env!("CARGO_BIN_EXE_lazarobox-shell"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let go_run = |contain: bool| {
        let scratch = Scratch::unique(&home.join("run"), "run").unwrap();
        let layout = Layout {
            tool: Program::Go,
            home: home.clone(),
            root: root.clone(),
            program: go.clone(),
            tmp: scratch.path().to_path_buf(),
            vars: Vars::default(),
            started: Vec::new(),
        };
        let mut spec = toolchain_spec_listed(&layout, &resolve, &list).expect("a spec for go");
        if contain {
            spec.contain = true;
            spec.home = Some(home.clone());
            let env = scrub(&read, &root, scratch.path());
            if let Some(why) = containment(&helper, &spec, &env, &root) {
                eprintln!("skipped the contained run: {why:?}");
                return;
            }
        }
        let job = Job {
            helper: helper.clone(),
            spec,
            tool: Some(Program::Go),
            program: go.clone(),
            argv: vec!["run".into(), ".".into()],
            root: root.clone(),
            cwd: root.clone(),
            dir: Arc::new(fs::File::open(&root).unwrap().into()),
            scratch,
            timeout: std::time::Duration::from_secs(120),
            build_env: Vec::new(),
            unreported: Unreported::default(),
        };
        let ran = rt.block_on(run_jailed(job, &read)).unwrap();
        assert_eq!(ran.not_enforced, None);
        assert_eq!(
            ran.done.ended.exit,
            Some(0),
            "contain={contain}: {}",
            ran.done.capture.text()
        );
        assert!(ran.done.capture.text().contains("ran"));
    };
    // The first run fills the cache; the later ones find the program in it.
    for contain in [false, false, true, true] {
        go_run(contain);
    }
}

// `run_shell`: bash runs a whole line under the command containment, with no
// arg0 of a tool, `.git` read-only and nothing of the home but what is granted.
#[tokio::test]
async fn a_command_line_runs_under_the_containment() {
    use lazarobox_shell::core::ai::toolchain::{
        Layout, Vars, command_line_grants, toolchain_spec_listed,
    };
    use lazarobox_shell::core::ai::tools::allow::Program;
    use lazarobox_shell::runtime::jail::{list, resolve};
    use lazarobox_shell::runtime::tools::{runner, scratch::Scratch};
    use std::ffi::OsString;
    use std::sync::Arc;

    if !jail_available() || !private_proc_available() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, root) = (base.join("home"), base.join("proj"));
    // No repository: the run reserves the name, so no hook can be planted.
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("secret"), "kept").unwrap();
    let bash = fs::canonicalize("/usr/bin/bash").unwrap();
    let scratch = Scratch::unique(&base.join("run"), "run").unwrap();
    let layout = Layout {
        tool: Program::Cargo,
        home: home.clone(),
        root: root.clone(),
        program: bash.clone(),
        tmp: scratch.path().to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let mut spec = toolchain_spec_listed(&layout, &resolve, &list).unwrap();
    let bins: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    command_line_grants(&mut spec, &home, &bins, &resolve).unwrap();
    spec.contain = true;
    spec.home = Some(home.clone());
    spec.locked = vec![root.join(".git")];
    let line = "echo hi | tr a-z A-Z && echo \"$0\"; mkdir -p .git/hooks || echo locked; \
                cat \"$HOME/secret\" || echo covered";
    let job = runner::Job {
        helper: PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell")),
        spec,
        tool: None,
        program: bash,
        argv: ["--noprofile", "--norc", "-c", line]
            .map(OsString::from)
            .to_vec(),
        root: root.clone(),
        cwd: root.clone(),
        dir: Arc::new(fs::File::open(&root).unwrap().into()),
        scratch,
        timeout: std::time::Duration::from_secs(60),
        build_env: Vec::new(),
        unreported: runner::Unreported::default(),
    };
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => Some(OsString::from("/usr/bin:/bin")),
        _ => None,
    };
    let ran = runner::run_jailed(job, &read).await.unwrap();
    let said = ran.done.capture.text();
    assert_eq!(ran.not_enforced, None, "{said}");
    for part in ["HI\n", "bash\n", "locked\n", "covered\n"] {
        assert!(said.contains(part), "{part:?}: {said}");
    }
    assert!(!said.contains("kept"), "{said}");
    assert!(!root.join(".git").exists());
}

// A contained command has its own limit of processes: the kernel counts them
// per user namespace since 5.14, so the user's own do not count.
#[test]
fn a_contained_command_has_its_own_limit_of_processes() {
    if !jail_available() || !private_proc_available() {
        return;
    }
    let Ok(python) = fs::canonicalize("/usr/bin/python3") else {
        eprintln!("skipped: /usr/bin/python3 is not installed");
        return;
    };
    // At most 20 children, each gone in two seconds.
    let count = "import os,resource,time\n\
        print(resource.getrlimit(resource.RLIMIT_NPROC)[0], flush=True)\n\
        resource.setrlimit(resource.RLIMIT_NPROC, (8, 8))\n\
        n = 0\n\
        for i in range(20):\n \
        try: pid = os.fork()\n \
        except OSError: break\n \
        if pid == 0:\n  time.sleep(2)\n  os._exit(0)\n \
        n += 1\n\
        print(n)\n";
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let out = run(&job(python.to_str().unwrap(), &["-S", "-c", count], |s| {
        s.contain = true;
        s.home = Some(fs::canonicalize(home.path()).unwrap());
    }));
    let said = stdout(&out);
    let lines: Vec<u64> = said.lines().filter_map(|l| l.trim().parse().ok()).collect();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        matches!(lines[..], [limit, n] if limit <= 4096 && (1..20).contains(&n)),
        "{said}"
    );
}

// M-1: go stamps the repository it finds; the reserved `.git` is none.
// `run_shell`: bash runs a whole line under the command containment, with no
// arg0 of a tool, `.git` read-only and nothing of the home but what is granted.
#[tokio::test]
async fn go_builds_where_git_is_only_reserved() {
    use lazarobox_shell::core::ai::toolchain::{
        Layout, Vars, command_line_grants, join_grants, toolchain_spec_listed,
    };
    use lazarobox_shell::core::ai::tools::allow::Program;
    use lazarobox_shell::runtime::jail::{list, resolve};
    use lazarobox_shell::runtime::tools::{runner, scratch::Scratch};
    use std::ffi::OsString;
    use std::sync::Arc;

    if !jail_available() || !private_proc_available() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, root) = (base.join("home"), base.join("proj"));
    // No repository: the run reserves the name, so no hook can be planted.
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("go.mod"), "module probe\n\ngo 1.20\n").unwrap();
    fs::write(root.join("main.go"), "package main\n\nfunc main() {}\n").unwrap();
    if fs::canonicalize("/usr/bin/go").is_err() {
        eprintln!("skipped: /usr/bin/go is not installed");
        return;
    }
    fs::create_dir_all(home.join(".cache/go-build")).unwrap();
    fs::write(home.join("secret"), "kept").unwrap();
    let bash = fs::canonicalize("/usr/bin/bash").unwrap();
    let scratch = Scratch::unique(&base.join("run"), "run").unwrap();
    let layout = Layout {
        tool: Program::Go,
        home: home.clone(),
        root: root.clone(),
        program: bash.clone(),
        tmp: scratch.path().to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let mut spec = toolchain_spec_listed(&layout, &resolve, &list).unwrap();
    let bins: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    command_line_grants(&mut spec, &home, &bins, &resolve).unwrap();
    // As a command line gets them: each tool's own grants, from where its
    // program really is.
    let go = Layout {
        program: fs::canonicalize("/usr/bin/go").unwrap(),
        ..layout
    };
    join_grants(
        &mut spec,
        toolchain_spec_listed(&go, &resolve, &list).unwrap(),
    );
    spec.contain = true;
    spec.home = Some(home.clone());
    spec.locked = vec![root.join(".git")];
    let line = "go build ./... && echo built";
    let job = runner::Job {
        helper: PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell")),
        spec,
        tool: None,
        program: bash,
        argv: ["--noprofile", "--norc", "-c", line]
            .map(OsString::from)
            .to_vec(),
        root: root.clone(),
        cwd: root.clone(),
        dir: Arc::new(fs::File::open(&root).unwrap().into()),
        scratch,
        timeout: std::time::Duration::from_secs(60),
        build_env: Vec::new(),
        unreported: runner::Unreported::default(),
    };
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => Some(OsString::from("/usr/bin:/bin")),
        _ => None,
    };
    let ran = runner::run_jailed(job, &read).await.unwrap();
    let said = ran.done.capture.text();
    assert_eq!(ran.not_enforced, None, "{said}");
    assert!(said.contains("built"), "{said}");
    assert!(!root.join(".git").exists());
}

// S-3: were lazarobox killed, the helper that stays with the command still
// holds the reserved folder, and the command itself never has it.
#[tokio::test]
async fn the_helper_holds_the_reserved_folder_and_the_command_does_not() {
    use lazarobox_shell::core::ai::toolchain::{
        Layout, Vars, command_line_grants, toolchain_spec_listed,
    };
    use lazarobox_shell::core::ai::tools::allow::Program;
    use lazarobox_shell::runtime::jail::{list, resolve};
    use lazarobox_shell::runtime::tools::{runner, scratch::Scratch};
    use std::ffi::OsString;
    use std::sync::Arc;

    if !jail_available() || !private_proc_available() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, root) = (base.join("home"), base.join("proj"));
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&root).unwrap();
    let lzr = root.join(".lzr");
    let bash = fs::canonicalize("/usr/bin/bash").unwrap();
    let scratch = Scratch::unique(&base.join("run"), "run").unwrap();
    let layout = Layout {
        tool: Program::Go,
        home: home.clone(),
        root: root.clone(),
        program: bash.clone(),
        tmp: scratch.path().to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let mut spec = toolchain_spec_listed(&layout, &resolve, &list).unwrap();
    let bins: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    command_line_grants(&mut spec, &home, &bins, &resolve).unwrap();
    spec.contain = true;
    spec.home = Some(home.clone());
    spec.locked = vec![lzr.clone()];
    // It waits for the test to say it has looked.
    let line = "ls -l /proc/$$/fd; echo up > up; while [ ! -e seen ]; do sleep 0.05; done";
    let job = runner::Job {
        helper: PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell")),
        spec,
        tool: None,
        program: bash,
        argv: ["--noprofile", "--norc", "-c", line]
            .map(OsString::from)
            .to_vec(),
        root: root.clone(),
        cwd: root.clone(),
        dir: Arc::new(fs::File::open(&root).unwrap().into()),
        scratch,
        timeout: std::time::Duration::from_secs(60),
        build_env: Vec::new(),
        unreported: runner::Unreported::default(),
    };
    let (up, seen) = (root.join("up"), root.join("seen"));
    let looking = std::thread::spawn(move || {
        for _ in 0..600 {
            if up.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let me = std::process::id().to_string();
        let holders = fs::read_dir("/proc")
            .unwrap()
            .flatten()
            // Numbers only: `self` is this process again.
            .filter(|process| {
                let name = process.file_name().to_string_lossy().into_owned();
                name != me && name.parse::<u32>().is_ok()
            })
            .filter(|process| {
                fs::read_dir(process.path().join("fd")).is_ok_and(|fds| {
                    fds.flatten().any(|fd| {
                        // The descriptor that carries the lock, not one that
                        // only names the folder.
                        let about = process.path().join("fdinfo").join(fd.file_name());
                        fs::read_link(fd.path()).is_ok_and(|to| to == lzr)
                            && fs::read_to_string(about).is_ok_and(|info| info.contains("FLOCK"))
                    })
                })
            })
            .count();
        fs::write(seen, "").unwrap();
        holders
    });
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => Some(OsString::from("/usr/bin:/bin")),
        _ => None,
    };
    let ran = runner::run_jailed(job, &read).await.unwrap();
    let said = ran.done.capture.text();
    assert_eq!(ran.not_enforced, None, "{said}");
    assert!(!said.contains(".lzr"), "{said}");
    assert!(looking.join().unwrap() >= 1, "{said}");
}

// H1: the name a run reserves where there is none is the pointer file of a
// linked worktree elsewhere, which stays read-only.
#[tokio::test]
async fn a_linked_worktree_s_git_file_stays_locked() {
    use lazarobox_shell::core::ai::toolchain::{
        Layout, Vars, command_line_grants, toolchain_spec_listed,
    };
    use lazarobox_shell::core::ai::tools::allow::Program;
    use lazarobox_shell::runtime::jail::{list, resolve};
    use lazarobox_shell::runtime::tools::{runner, scratch::Scratch};
    use std::ffi::OsString;
    use std::sync::Arc;

    if !jail_available() || !private_proc_available() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, root) = (base.join("home"), base.join("proj"));
    fs::create_dir_all(&root).unwrap();
    let pointer = "gitdir: /elsewhere/.git/worktrees/proj\n";
    fs::write(root.join(".git"), pointer).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("secret"), "kept").unwrap();
    let bash = fs::canonicalize("/usr/bin/bash").unwrap();
    let scratch = Scratch::unique(&base.join("run"), "run").unwrap();
    let layout = Layout {
        tool: Program::Cargo,
        home: home.clone(),
        root: root.clone(),
        program: bash.clone(),
        tmp: scratch.path().to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let mut spec = toolchain_spec_listed(&layout, &resolve, &list).unwrap();
    let bins: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    command_line_grants(&mut spec, &home, &bins, &resolve).unwrap();
    spec.contain = true;
    spec.home = Some(home.clone());
    spec.locked = vec![root.join(".git")];
    let line = "echo x > .git || echo locked; rm -f .git || echo kept";
    let job = runner::Job {
        helper: PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell")),
        spec,
        tool: None,
        program: bash,
        argv: ["--noprofile", "--norc", "-c", line]
            .map(OsString::from)
            .to_vec(),
        root: root.clone(),
        cwd: root.clone(),
        dir: Arc::new(fs::File::open(&root).unwrap().into()),
        scratch,
        timeout: std::time::Duration::from_secs(60),
        build_env: Vec::new(),
        unreported: runner::Unreported::default(),
    };
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => Some(OsString::from("/usr/bin:/bin")),
        _ => None,
    };
    let ran = runner::run_jailed(job, &read).await.unwrap();
    let said = ran.done.capture.text();
    assert_eq!(ran.not_enforced, None, "{said}");
    assert!(said.contains("locked") && said.contains("kept"), "{said}");
    assert_eq!(fs::read_to_string(root.join(".git")).unwrap(), pointer);
}

// A program that a link in a `bin` folder leads to, outside the system
// folders: it runs and reads its own install.
#[tokio::test]
async fn a_tool_installed_outside_usr_runs_through_its_link() {
    use lazarobox_shell::core::ai::toolchain::{
        Layout, Vars, command_line_grants, join_grants, toolchain_spec_listed,
    };
    use lazarobox_shell::core::ai::tools::allow::Program;
    use lazarobox_shell::runtime::jail::{list, resolve};
    use lazarobox_shell::runtime::tools::{runner, scratch::Scratch};
    use std::ffi::OsString;
    use std::sync::Arc;

    if !jail_available() || !private_proc_available() {
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (home, root) = (base.join("home"), base.join("proj"));
    let install = base.join("toolcache/go/1.0/x64");
    fs::create_dir_all(install.join("bin")).unwrap();
    fs::create_dir_all(base.join("links")).unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(install.join("VERSION"), "go1.0-stand-in\n").unwrap();
    let tool = install.join("bin/go");
    let body = "#!/bin/sh\ncat \"$(dirname \"$(readlink -f \"$0\")\")/../VERSION\"\n";
    fs::write(&tool, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&tool, base.join("links/go")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("secret"), "kept").unwrap();
    let bash = fs::canonicalize("/usr/bin/bash").unwrap();
    let scratch = Scratch::unique(&base.join("run"), "run").unwrap();
    let layout = Layout {
        tool: Program::Go,
        home: home.clone(),
        root: root.clone(),
        program: bash.clone(),
        tmp: scratch.path().to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let mut spec = toolchain_spec_listed(&layout, &resolve, &list).unwrap();
    let bins: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    command_line_grants(&mut spec, &home, &bins, &resolve).unwrap();
    // As a command line gets them: each tool's own grants, from where its
    // program really is.
    let go = Layout {
        program: tool.clone(),
        ..layout
    };
    join_grants(
        &mut spec,
        toolchain_spec_listed(&go, &resolve, &list).unwrap(),
    );
    spec.contain = true;
    spec.home = Some(home.clone());
    spec.locked = vec![root.join(".git")];
    let line = format!("{}/links/go", base.display());
    let line = line.as_str();
    let job = runner::Job {
        helper: PathBuf::from(env!("CARGO_BIN_EXE_lazarobox-shell")),
        spec,
        tool: None,
        program: bash,
        argv: ["--noprofile", "--norc", "-c", line]
            .map(OsString::from)
            .to_vec(),
        root: root.clone(),
        cwd: root.clone(),
        dir: Arc::new(fs::File::open(&root).unwrap().into()),
        scratch,
        timeout: std::time::Duration::from_secs(60),
        build_env: Vec::new(),
        unreported: runner::Unreported::default(),
    };
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => Some(OsString::from("/usr/bin:/bin")),
        _ => None,
    };
    let ran = runner::run_jailed(job, &read).await.unwrap();
    let said = ran.done.capture.text();
    assert_eq!(ran.not_enforced, None, "{said}");
    assert!(said.contains("go1.0-stand-in"), "{said}");
}

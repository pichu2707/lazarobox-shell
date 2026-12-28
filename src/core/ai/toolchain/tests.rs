use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::*;
use crate::core::ai::jail::Os;
use crate::core::ai::tools::allow::Program;

const HOME: &str = "/home/u";
const ROOT: &str = "/home/u/proj";
const TMP: &str = "/run/lb/tmp/1";

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn paths(items: &[&str]) -> Vec<PathBuf> {
    items.iter().map(|s| p(s)).collect()
}

/// A fake file system: only the listed paths exist and none is a link.
fn fs(existing: &[&str]) -> impl Fn(&Path) -> Option<PathBuf> {
    let set: HashSet<PathBuf> = existing.iter().map(|s| p(s)).collect();
    move |path| set.contains(path).then(|| path.to_path_buf())
}

fn layout(tool: Program, program: &str) -> Layout {
    Layout {
        tool,
        home: p(HOME),
        root: p(ROOT),
        program: p(program),
        tmp: p(TMP),
        vars: Vars::default(),
        started: Vec::new(),
    }
}

const SYSTEM: [&str; 5] = ["/usr", "/bin", "/lib", "/lib64", "/usr/local"];

fn build(layout: &Layout, existing: &[&str]) -> Result<JailSpec, Refusal> {
    toolchain_spec(layout, &fs(existing))
}

fn system_plus(extra: &[&str]) -> Vec<PathBuf> {
    paths(&SYSTEM).into_iter().chain(paths(extra)).collect()
}

fn every_path(spec: &JailSpec) -> Vec<&PathBuf> {
    [
        &spec.rwx,
        &spec.rx,
        &spec.ro,
        &spec.rw,
        &spec.ro_files,
        &spec.rw_files,
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn cargo_gets_its_bin_and_rustup_home_and_the_registry_caches() {
    let l = layout(Program::Cargo, "/home/u/.cargo/bin/rustup");
    let exist = [
        "/home/u/.cargo/registry",
        "/home/u/.cargo/git",
        "/home/u/.npm/_cacache",
    ];
    let spec = build(&l, &exist).unwrap();
    assert_eq!(spec.rwx, paths(&[ROOT]));
    assert_eq!(
        spec.rx,
        system_plus(&["/home/u/.cargo/bin", "/home/u/.rustup"])
    );
    assert_eq!(
        spec.rw,
        paths(&[
            TMP,
            "/home/u/.npm/_cacache",
            "/home/u/.cargo/registry",
            "/home/u/.cargo/git"
        ])
    );
    assert_eq!(spec.check_exec(Os::Linux, &[]), Ok(()));
}

#[test]
fn cargo_home_and_rustup_home_follow_the_environment() {
    let mut l = layout(Program::Cargo, "/opt/c/bin/rustup");
    l.vars.cargo_home = Some(p("/opt/c"));
    l.vars.rustup_home = Some(p("/opt/r"));
    let spec = build(&l, &["/opt/c/registry"]).unwrap();
    assert_eq!(spec.rx, system_plus(&["/opt/c/bin", "/opt/r"]));
    assert_eq!(spec.rw, paths(&[TMP, "/opt/c/registry"]));
}

#[test]
fn a_system_cargo_adds_no_toolchain_root() {
    let spec = build(&layout(Program::Cargo, "/usr/bin/cargo"), &[]).unwrap();
    assert_eq!(spec.rx, system_plus(&[]));
}

#[test]
fn the_node_root_of_nvm_volta_and_fnm_is_executable() {
    let cases = [
        (
            "/home/u/.nvm/versions/node/v20.1.0/lib/node_modules/npm/bin/npm-cli.js",
            "/home/u/.nvm/versions/node/v20.1.0",
        ),
        (
            "/home/u/.volta/tools/image/node/20.1.0/bin/node",
            "/home/u/.volta",
        ),
        (
            "/home/u/.local/share/fnm/node-versions/v20.1.0/installation/lib/node_modules/pnpm/bin/pnpm.cjs",
            "/home/u/.local/share/fnm/node-versions/v20.1.0/installation",
        ),
    ];
    for (program, root) in cases {
        let spec = build(&layout(Program::Pnpm, program), &["/home/u/.npm/_cacache"]).unwrap();
        assert_eq!(spec.rx, system_plus(&[root]), "{program}");
        assert_eq!(spec.rw, paths(&[TMP, "/home/u/.npm/_cacache"]), "{program}");
    }
}

// #1131: no run reads or writes anything under `~/.bun/install`. bun links
// `node_modules` to that cache and does not verify it, so one project's run
// could change another's dependencies.
#[test]
fn no_program_is_granted_anything_under_the_bun_install_folder() {
    let exist = [
        "/home/u/.bun/install",
        "/home/u/.bun/install/cache",
        "/home/u/.bun/install/global",
    ];
    for (tool, program) in [
        (Program::Cargo, "/usr/bin/cargo"),
        (Program::Npm, "/usr/bin/npm"),
        (Program::Pnpm, "/usr/bin/pnpm"),
        (Program::Yarn, "/usr/bin/yarn"),
        (Program::Bun, "/home/u/.bun/bin/bun"),
        (Program::Pytest, "/usr/bin/pytest"),
        (Program::Python3, "/usr/bin/python3"),
        (Program::Go, "/usr/bin/go"),
    ] {
        let spec = build(&layout(tool, program), &exist).unwrap();
        let granted: Vec<_> = (every_path(&spec).into_iter())
            .filter(|path| path.starts_with("/home/u/.bun/install"))
            .collect();
        assert!(granted.is_empty(), "{tool:?}: {granted:?}");
    }
}

#[test]
fn bun_gets_its_bin_and_no_cache() {
    let spec = build(&layout(Program::Bun, "/home/u/.bun/bin/bun"), &[]).unwrap();
    assert_eq!(spec.rx, system_plus(&["/home/u/.bun/bin"]));
    assert_eq!(spec.rw, paths(&[TMP]));
    assert_eq!(spec.check_exec(Os::Linux, &[]), Ok(()));
    // Installed with a node version manager (`npm i -g bun`).
    let program = "/home/u/.nvm/versions/node/v20.1.0/lib/node_modules/bun/bin/bun.exe";
    let spec = build(&layout(Program::Bun, program), &[]).unwrap();
    assert_eq!(
        spec.rx,
        system_plus(&["/home/u/.nvm/versions/node/v20.1.0"])
    );
    // Anywhere else in the home it is refused.
    let program = "/home/u/Downloads/bun";
    assert_eq!(
        build(&layout(Program::Bun, program), &[]),
        Err(Refusal::Program(p(program)))
    );
}

#[test]
fn a_node_outside_the_known_managers_is_refused() {
    let program = "/home/u/Downloads/node/bin/npm";
    assert_eq!(
        build(&layout(Program::Npm, program), &[]),
        Err(Refusal::Program(p(program)))
    );
}

#[test]
fn go_runs_from_goroot_or_from_the_folder_above_its_bin() {
    let mut l = layout(Program::Go, "/home/u/sdk/go1.22/bin/go");
    let exist = ["/home/u/go/pkg/mod/cache", "/home/u/.cache/go-build"];
    let spec = build(&l, &exist).unwrap();
    assert_eq!(spec.rx, system_plus(&["/home/u/sdk/go1.22"]));
    assert_eq!(spec.rw, paths(&[TMP, "/home/u/.cache/go-build"]));
    l.vars.goroot = Some(p("/home/u/sdk/go1.22"));
    let spec = build(&l, &[]).unwrap();
    assert_eq!(spec.rx, system_plus(&["/home/u/sdk/go1.22"]));
    l.program = p("/home/u/sdk/go1.22/bin/go");
    l.vars.goroot = Some(p("/home/u/sdk/other"));
    assert_eq!(build(&l, &[]), Err(Refusal::Program(l.program.clone())));
    // Under the system rx already: no root of its own.
    let usr = build(&layout(Program::Go, "/usr/local/go/bin/go"), &[]).unwrap();
    assert_eq!(usr.rx, system_plus(&[]));
}

#[test]
fn pytest_runs_from_a_venv_outside_the_root_or_its_own_file() {
    let venv = "/home/u/.local/pipx/venvs/pytest";
    let l = layout(
        Program::Pytest,
        "/home/u/.local/pipx/venvs/pytest/bin/pytest",
    );
    let spec = build(&l, &["/home/u/.local/pipx/venvs/pytest/pyvenv.cfg"]).unwrap();
    assert_eq!(spec.rx, system_plus(&[venv]));
    let user = layout(Program::Pytest, "/home/u/.local/bin/pytest");
    assert_eq!(
        build(&user, &[]).unwrap().rx,
        system_plus(&["/home/u/.local/bin/pytest"])
    );
    let system = build(&layout(Program::Pytest, "/usr/bin/pytest"), &[]).unwrap();
    assert_eq!(system.rx, system_plus(&[]));
}

// #775: the python3 the PATH resolves to gets pytest's rules and no venv
// handling (`find` canonicalizes, so a venv `bin/python3` never reaches here as
// a venv path). Outside the system rx paths only a self-contained install
// works (see below).
#[test]
fn python3_gets_the_system_rules_and_no_venv_handling() {
    let system = build(&layout(Program::Python3, "/usr/bin/python3"), &[]).unwrap();
    assert_eq!(system.rx, system_plus(&[]));
    // Outside the system paths, with no standard library found beside it, it
    // is refused up front, naming the interpreter (#794). Pytest keeps its
    // own rule.
    for program in [
        "/home/u/.pyenv/versions/3.12/bin/python3",
        "/home/linuxbrew/.linuxbrew/bin/python3",
        "/opt/python/bin/python3",
    ] {
        assert_eq!(
            build(&layout(Program::Python3, program), &[]),
            Err(Refusal::Interpreter(p(program))),
            "{program}"
        );
    }
    for program in ["/home/u/proj/.venv/bin/python3", "/home/u/proj/bin/python3"] {
        assert_eq!(
            build(&layout(Program::Python3, program), &[]),
            Err(Refusal::InRoot(p(program))),
            "{program}"
        );
    }
}

// #794 (option A, self-contained installs only): the folder above the `bin`
// that holds `python3.X` is granted when its own standard library sits in
// `lib/python3.X`, as pyenv, uv and python.org builds have it.
#[test]
fn a_self_contained_python3_gets_its_prefix() {
    for (program, prefix) in [
        (
            "/home/u/.pyenv/versions/3.12.1/bin/python3.12",
            "/home/u/.pyenv/versions/3.12.1",
        ),
        (
            "/home/u/.local/share/uv/python/cpython-3.12.4-linux-x86_64-gnu/bin/python3.12",
            "/home/u/.local/share/uv/python/cpython-3.12.4-linux-x86_64-gnu",
        ),
        ("/opt/python/3.13/bin/python3.13t", "/opt/python/3.13"),
    ] {
        let name = Path::new(program).file_name().unwrap().to_str().unwrap();
        let landmark = format!("{prefix}/lib/{name}/os.py");
        let spec = build(&layout(Program::Python3, program), &[&landmark]).unwrap();
        assert_eq!(spec.rx, system_plus(&[prefix]), "{program}");
        assert!(
            spec.rw.iter().all(|rw| !rw.starts_with(prefix)),
            "{program}"
        );
    }
}

#[test]
fn a_python3_that_is_not_self_contained_keeps_the_refusal() {
    let refused = |program: &str, existing: &[&str]| {
        assert_eq!(
            build(&layout(Program::Python3, program), existing),
            Err(Refusal::Interpreter(p(program))),
            "{program}"
        );
    };
    // No standard library beside it.
    refused("/home/u/.pyenv/versions/3.12.1/bin/python3.12", &[]);
    // A name without its version: no landmark to look for.
    refused(
        "/opt/python/bin/python3",
        &["/opt/python/lib/python3/os.py"],
    );
    // Not in a `bin` folder.
    refused("/opt/python/python3.12", &["/opt/lib/python3.12/os.py"]);
    // A Homebrew keg holds its stdlib but not its site-packages (#794).
    let keg = "/home/linuxbrew/.linuxbrew/Cellar/python@3.13/3.13.1";
    refused(
        &format!("{keg}/bin/python3.13"),
        &[&format!("{keg}/lib/python3.13/os.py")],
    );
    // A prefix too broad to grant: the home folder itself.
    refused("/home/u/bin/python3.12", &["/home/u/lib/python3.12/os.py"]);
}

// Verifier probes (#794): a prefix in a credential or scratch place, or a
// landmark that links out of the prefix, is never granted.
#[test]
fn a_python3_prefix_in_a_credential_or_scratch_place_is_refused() {
    for prefix in [
        "/home/u/.ssh/x",
        "/home/u/.aws",
        "/home/u/.gnupg",
        "/home/u/.local",
        "/tmp",
        "/home",
    ] {
        let program = format!("{prefix}/bin/python3.12");
        let landmark = format!("{prefix}/lib/python3.12/os.py");
        assert_eq!(
            build(&layout(Program::Python3, &program), &[&landmark]),
            Err(Refusal::Interpreter(p(&program))),
            "{prefix}"
        );
    }
}

#[test]
fn a_python3_landmark_that_links_out_of_its_prefix_is_refused() {
    let program = "/opt/py/bin/python3.12";
    let spec = toolchain_spec(&layout(Program::Python3, program), &|path: &Path| {
        (path == Path::new("/opt/py/lib/python3.12/os.py")).then(|| p("/usr/lib/python3.12/os.py"))
    });
    assert_eq!(spec, Err(Refusal::Interpreter(p(program))));
}

#[test]
fn a_pyenv_shim_is_refused() {
    let shim = "/home/u/.pyenv/shims/python3";
    assert_eq!(
        build(&layout(Program::Python3, shim), &[]),
        Err(Refusal::Interpreter(p(shim)))
    );
}

#[test]
fn only_the_root_venv_pytest_may_live_in_the_root() {
    let spec = build(
        &layout(Program::Pytest, "/home/u/proj/.venv/bin/pytest"),
        &[],
    )
    .unwrap();
    assert_eq!(spec.rx, system_plus(&[]));
    for (tool, program) in [
        (Program::Pytest, "/home/u/proj/bin/pytest"),
        (Program::Pytest, "/home/u/proj/.venv/bin/other"),
        (Program::Npm, "/home/u/proj/node_modules/.bin/npm"),
        (Program::Cargo, "/home/u/proj/target/debug/cargo"),
    ] {
        assert_eq!(
            build(&layout(tool, program), &[]),
            Err(Refusal::InRoot(p(program))),
            "{program}"
        );
    }
}

#[test]
fn a_broad_or_relative_root_is_refused() {
    for root in [
        "/home/u",
        "/tmp/proj",
        "/",
        "/home/u/.ssh",
        "/home/u/.claude/x",
    ] {
        let mut l = layout(Program::Cargo, "/usr/bin/cargo");
        l.root = p(root);
        assert_eq!(build(&l, &[]), Err(Refusal::Root(p(root))), "{root}");
    }
    let mut l = layout(Program::Cargo, "/usr/bin/cargo");
    l.root = p("proj");
    assert_eq!(build(&l, &[]), Err(Refusal::NotCanonical(p("proj"))));
}

#[test]
fn a_root_over_a_credential_file_is_refused() {
    let mut l = layout(Program::Cargo, "/usr/bin/cargo");
    for root in ["/home/u/.cargo", "/home/u/.cargo/credentials.toml"] {
        l.root = p(root);
        assert_eq!(build(&l, &[]), Err(Refusal::Never(p(root))), "{root}");
    }
}

#[test]
fn no_class_ever_reaches_a_credential_place_or_home() {
    let l = layout(Program::Cargo, "/home/u/.cargo/bin/rustup");
    let exist = ["/home/u/.cargo/registry", "/home/u/.cargo/git"];
    let spec = build(&l, &exist).unwrap();
    let never = [
        "/home/u/.ssh",
        "/home/u/.gnupg",
        "/home/u/.aws",
        "/home/u/.cargo/credentials",
        "/home/u/.cargo/credentials.toml",
        "/home/u/.gitconfig",
    ];
    for granted in every_path(&spec) {
        assert!(!Path::new(HOME).starts_with(granted), "{granted:?}");
        for bad in never {
            let bad = Path::new(bad);
            assert!(
                !granted.starts_with(bad) && !bad.starts_with(granted),
                "{granted:?} vs {bad:?}"
            );
        }
    }
}

#[test]
fn the_system_files_match_the_cli_jail() {
    let spec = build(&layout(Program::Cargo, "/usr/bin/cargo"), &[]).unwrap();
    assert!(spec.ro.contains(&p("/etc")));
    assert!(spec.ro_files.contains(&p("/dev/urandom")));
    assert_eq!(spec.rw_files, paths(&["/dev/null"]));
}

#[test]
fn a_cache_inside_an_execute_place_is_dropped_not_made_writable() {
    // The Docker rust layout: `/usr/local` is in the system rx and the cargo
    // home lives under it, so its registry would be writable AND executable.
    let mut l = layout(Program::Cargo, "/usr/local/cargo/bin/cargo");
    l.vars.cargo_home = Some(p("/usr/local/cargo"));
    l.vars.rustup_home = Some(p("/usr/local/rustup"));
    // The credential files of that home sit inside the system rx, which
    // Landlock cannot carve out: refused, never a writable+executable cache.
    let exist = ["/usr/local/cargo/registry", "/usr/local/cargo/git"];
    assert_eq!(build(&l, &exist), Err(Refusal::Never(p("/usr"))));
    // Go: `~/go` is the goroot of a go in `~/go/bin`, and holds `pkg/mod`.
    let l = layout(Program::Go, "/home/u/go/bin/go");
    let spec = build(&l, &["/home/u/go/pkg/mod", "/home/u/.cache/go-build"]).unwrap();
    assert_eq!(spec.rx, system_plus(&["/home/u/go"]));
    assert_eq!(spec.rw, paths(&[TMP, "/home/u/.cache/go-build"]));
    // An rwx root over a cache already writes it: nothing to grant twice.
    let mut l = layout(Program::Go, "/usr/bin/go");
    l.root = p("/home/u/go");
    let spec = build(&l, &["/home/u/go/pkg/mod"]).unwrap();
    assert_eq!(spec.rw, paths(&[TMP]));
}

#[test]
fn a_private_tmp_inside_an_execute_place_is_refused() {
    let mut l = layout(Program::Cargo, "/usr/bin/cargo");
    l.tmp = p("/usr/local/tmp/1");
    assert_eq!(
        build(&l, &[]),
        Err(Refusal::WritableExec {
            rx: p("/usr"),
            rw: p("/usr/local/tmp/1"),
        })
    );
}

#[test]
fn a_system_go_is_covered_by_the_system_rx() {
    let spec = build(&layout(Program::Go, "/usr/bin/go"), &[]).unwrap();
    assert_eq!(spec.rx, system_plus(&[]));
    let spec = build(&layout(Program::Go, "/usr/local/go/bin/go"), &[]).unwrap();
    assert_eq!(spec.rx, system_plus(&[]));
}

// --- Homebrew on Linux ---

const BREW: &str = "/home/linuxbrew/.linuxbrew";

/// A fake Homebrew prefix: what exists, and the links `opt` and `etc` hold.
fn brew(extra: &[&str]) -> impl Fn(&Path) -> Option<PathBuf> {
    let at = |rest: &str| format!("{BREW}/{rest}");
    let links = [
        ("opt/openssl@4", "Cellar/openssl@4/4.1.1"),
        ("opt/libuv", "Cellar/libuv/1.53.0"),
        ("etc/openssl@4/cert.pem", "etc/ca-certificates/cert.pem"),
    ]
    .map(|(from, to)| (p(&at(from)), p(&at(to))));
    let mut existing: HashSet<PathBuf> = [
        "bin/brew",
        "lib",
        "Cellar/node/26.15.0/lib",
        "Cellar/openssl@4/4.1.1/lib",
        "Cellar/libuv/1.53.0/lib",
        "Cellar/python@3.15/3.15.3/lib",
        "lib/python3.15/site-packages",
        "etc/openssl@4/openssl.cnf",
        "etc/ca-certificates/cert.pem",
    ]
    .iter()
    .map(|rest| p(&at(rest)))
    .collect();
    existing.extend(extra.iter().map(|s| p(s)));
    move |path| {
        let real = links
            .iter()
            .find_map(|(from, to)| path.strip_prefix(from).ok().map(|rest| (to, rest)))
            .map(|(to, rest)| match rest.as_os_str().is_empty() {
                true => to.clone(),
                false => to.join(rest),
            })
            .unwrap_or_else(|| path.to_path_buf());
        existing.contains(&real).then_some(real)
    }
}

fn in_brew(rest: &str) -> PathBuf {
    p(&format!("{BREW}/{rest}"))
}

/// The brew `node`, with the search path its binary has.
fn brew_node() -> Started {
    Started {
        file: in_brew("Cellar/node/26.15.0/bin/node"),
        lib_dirs: [
            "Cellar/node/26.15.0/lib",
            "opt/gcc/lib/gcc/current",
            "opt/openssl@4/lib",
            "opt/libuv/lib",
            "lib",
        ]
        .map(in_brew)
        .to_vec(),
        loader: Some(p("/usr/lib64/ld-linux-x86-64.so.2")),
    }
}

fn brewed(tool: Program, program: &str, started: Vec<Started>) -> Result<JailSpec, Refusal> {
    let mut layout = layout(tool, &format!("{BREW}/{program}"));
    layout.started = started;
    toolchain_spec(&layout, &brew(&[]))
}

/// What `spec` grants below the prefix, by kind.
fn granted(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| path.strip_prefix(BREW).ok())
        .map(|rest| rest.display().to_string())
        .collect()
}

#[test]
fn a_brew_npm_gets_its_package_its_node_and_what_node_loads() {
    let spec = brewed(
        Program::Npm,
        "lib/node_modules/npm/bin/npm-cli.js",
        vec![brew_node()],
    )
    .unwrap();
    assert_eq!(
        granted(&spec.rx),
        ["lib/node_modules/npm", "Cellar/node/26.15.0"]
    );
    // Libraries only: never the prefix's `lib`, which holds the global packages.
    assert_eq!(
        granted(&spec.ro),
        [
            "Cellar/node/26.15.0/lib",
            "Cellar/openssl@4/4.1.1/lib",
            "Cellar/libuv/1.53.0/lib",
        ]
    );
    assert_eq!(
        granted(&spec.ro_files),
        ["etc/openssl@4/openssl.cnf", "etc/ca-certificates/cert.pem"]
    );
    assert_eq!(granted(&spec.rw), Vec::<String>::new());
    assert_eq!(granted(&spec.rw_files), Vec::<String>::new());
    for whole in [
        "",
        "var",
        "etc",
        "lib",
        "bin",
        "opt",
        "Cellar",
        "lib/node_modules",
    ] {
        let path = if whole.is_empty() {
            p(BREW)
        } else {
            in_brew(whole)
        };
        assert!(every_path(&spec).iter().all(|g| **g != path), "{whole}");
    }
}

#[test]
fn every_brew_tool_is_covered_by_the_same_rule() {
    for (tool, program, keg) in [
        (
            Program::Pnpm,
            "lib/node_modules/pnpm/bin/pnpm.cjs",
            "lib/node_modules/pnpm",
        ),
        (
            Program::Yarn,
            "lib/node_modules/@yarnpkg/cli-dist/bin/yarn.js",
            "lib/node_modules/@yarnpkg/cli-dist",
        ),
        (
            Program::Pnpm,
            "Cellar/pnpm/10.1.0/libexec/bin/pnpm.cjs",
            "Cellar/pnpm/10.1.0",
        ),
        (
            Program::Yarn,
            "Cellar/yarn/1.22.22/libexec/bin/yarn",
            "Cellar/yarn/1.22.22",
        ),
        (
            Program::Npm,
            "Cellar/node/26.15.0/libexec/bin/npm-cli.js",
            "Cellar/node/26.15.0",
        ),
        (
            Program::Go,
            "Cellar/go/1.26.0/libexec/bin/go",
            "Cellar/go/1.26.0",
        ),
        (
            Program::Pytest,
            "Cellar/pytest/9.0.1/libexec/bin/pytest",
            "Cellar/pytest/9.0.1",
        ),
        (
            Program::Python3,
            "Cellar/python@3.15/3.15.3/bin/python3.15",
            "Cellar/python@3.15/3.15.3",
        ),
    ] {
        let spec = brewed(tool, program, Vec::new()).unwrap_or_else(|e| panic!("{program}: {e:?}"));
        assert!(
            granted(&spec.rx).contains(&keg.to_owned()),
            "{program}: {:?}",
            spec.rx
        );
    }
}

#[test]
fn a_brew_python_reads_the_prefix_s_site_packages() {
    let python = Started {
        file: in_brew("Cellar/python@3.15/3.15.3/bin/python3.15"),
        lib_dirs: vec![in_brew("Cellar/python@3.15/3.15.3/lib")],
        loader: None,
    };
    let spec = brewed(
        Program::Pytest,
        "Cellar/pytest/9.0.1/libexec/bin/pytest",
        vec![python],
    )
    .unwrap();
    assert_eq!(
        granted(&spec.rx),
        ["Cellar/pytest/9.0.1", "Cellar/python@3.15/3.15.3"]
    );
    assert_eq!(
        granted(&spec.ro),
        [
            "lib/python3.15/site-packages",
            "Cellar/python@3.15/3.15.3/lib"
        ]
    );
}

#[test]
fn brew_s_own_loader_gets_its_keg() {
    let mut node = brew_node();
    node.loader = Some(in_brew("Cellar/glibc/2.42/lib/ld-linux-x86-64.so.2"));
    let spec = brewed(
        Program::Npm,
        "lib/node_modules/npm/bin/npm-cli.js",
        vec![node],
    )
    .unwrap();
    assert!(granted(&spec.rx).contains(&"Cellar/glibc/2.42".to_owned()));
}

#[test]
fn only_a_formula_or_a_global_package_of_a_real_prefix_is_granted() {
    let refused = |program: &str| {
        let layout = layout(Program::Npm, program);
        toolchain_spec(&layout, &brew(&[])).map(|spec| spec.rx)
    };
    // No `bin/brew`: a folder that only looks like a prefix.
    for program in [
        "/opt/x/Cellar/node/1/bin/npm",
        "/opt/x/lib/node_modules/npm/bin/npm-cli.js",
    ] {
        assert_eq!(refused(program), Err(Refusal::Program(p(program))));
    }
    // In the prefix, but no formula version or package folder above it.
    for rest in [
        "bin/npm",
        "Cellar/npm",
        "Cellar/node/npm",
        "lib/node_modules/npm.js",
        "lib/node_modules/@a/npm.js",
    ] {
        let program = in_brew(rest).display().to_string();
        assert_eq!(
            refused(&program),
            Err(Refusal::Program(p(&program))),
            "{rest}"
        );
    }
    // cargo is not one of the tools this rule covers.
    let cargo = in_brew("Cellar/rust/1.9/bin/cargo");
    let layout = layout(Program::Cargo, cargo.to_str().unwrap());
    assert_eq!(
        toolchain_spec(&layout, &brew(&[])),
        Err(Refusal::Program(cargo))
    );
}

#[test]
fn what_a_run_starts_inside_the_project_gets_nothing() {
    let prefix = format!("{ROOT}/brew");
    let mut layout = layout(Program::Npm, "/usr/bin/npm");
    layout.started = vec![Started {
        file: p(&format!("{prefix}/Cellar/node/1/bin/node")),
        ..Started::default()
    }];
    let exists = format!("{prefix}/bin/brew");
    let spec = toolchain_spec(&layout, &fs(&[&exists])).unwrap();
    assert_eq!(spec.rx, system_plus(&[]));
}

#[test]
fn a_loader_counts_only_when_it_is_the_glibc_of_the_executable_s_prefix() {
    for loader in [
        in_brew("Cellar/secrets/1/lib/ld.so"),
        in_brew("lib/node_modules/other/ld.so"),
        p("/home/u/other/Cellar/glibc/2.42/lib/ld.so"),
    ] {
        let mut node = brew_node();
        node.loader = Some(loader.clone());
        let mut layout = layout(Program::Npm, "/usr/bin/npm");
        layout.started = vec![node];
        let spec = toolchain_spec(&layout, &brew(&["/home/u/other/bin/brew"])).unwrap();
        assert_eq!(granted(&spec.rx), ["Cellar/node/26.15.0"], "{loader:?}");
        assert!(spec.rx.iter().all(|g| !g.starts_with("/home/u/other")));
    }
}

#[test]
fn a_first_line_leads_only_to_the_interpreters_of_the_covered_tools() {
    for other in [
        "Cellar/bash/5/bin/bash",
        "Cellar/ruby/3/bin/ruby",
        "lib/node_modules/other/bin/node-gyp",
    ] {
        let started = Started {
            file: in_brew(other),
            lib_dirs: vec![in_brew("Cellar/libuv/1.53.0/lib")],
            loader: None,
        };
        let spec = brewed(
            Program::Npm,
            "lib/node_modules/npm/bin/npm-cli.js",
            vec![started],
        )
        .unwrap();
        assert_eq!(granted(&spec.rx), ["lib/node_modules/npm"], "{other}");
        assert_eq!(granted(&spec.ro), Vec::<String>::new(), "{other}");
    }
}

// ---- what a writable cache may hold: only what nothing runs from outside ----

/// A file system of `dirs` and `files` under the home, listed and resolved.
fn built(tool: Program, program: &str, dirs: &[&str], files: &[&str]) -> JailSpec {
    let under = |name: &&str| p(&format!("/home/u/{name}"));
    let dirs: Vec<PathBuf> = dirs.iter().map(under).collect();
    let files: Vec<PathBuf> = files.iter().map(under).collect();
    let resolve = |path: &Path| {
        (dirs.iter().chain(&files))
            .any(|known| known.starts_with(path))
            .then(|| path.to_path_buf())
    };
    let list = |folder: &Path| {
        let mut out: Vec<(PathBuf, bool)> = (dirs.iter().chain(&files))
            .filter_map(|known| {
                let below = known.strip_prefix(folder).ok()?;
                let first = folder.join(below.components().next()?);
                let dir = !files.contains(&first);
                Some((first, dir))
            })
            .collect();
        out.sort();
        out.dedup();
        Some(out)
    };
    toolchain_spec_listed(&layout(tool, program), &resolve, &list).unwrap()
}

const NODE: &str = "/home/u/.nvm/versions/node/v20.1.0/bin/node";

fn written(spec: &JailSpec) -> Vec<String> {
    (spec.rw.iter().chain(&spec.rw_files))
        .filter_map(|path| path.strip_prefix("/home/u").ok())
        .map(|path| path.display().to_string())
        .collect()
}

#[test]
fn npm_writes_its_cache_and_never_what_npx_runs() {
    let dirs = [
        ".npm/_cacache",
        ".npm/_logs",
        ".npm/_npx",
        ".npm/_prebuilds",
    ];
    let spec = built(Program::Npm, NODE, &dirs, &[]);
    let want = [".npm/_cacache", ".npm/_logs", ".npm/_prebuilds"];
    assert_eq!(written(&spec), want);
}

// The user's store is linked into projects outside and holds what global
// installs run: a project keeps its own, so none of it is granted.
#[test]
fn nothing_of_the_user_s_pnpm_store_is_written() {
    let dirs = [
        ".local/share/pnpm/bin",
        ".local/share/pnpm/store/v10/files",
        ".local/share/pnpm/store/v11/links",
    ];
    let files = [".local/share/pnpm/store/v11/index.db"];
    let spec = built(Program::Pnpm, NODE, &dirs, &files);
    assert_eq!(written(&spec), Vec::<String>::new());
}

// Go runs a downloaded toolchain from `download/golang.org/toolchain`, so
// neither it nor any folder it could be made in is granted.
#[test]
fn go_writes_its_modules_and_never_a_downloaded_toolchain() {
    let dirs = [
        "go/bin",
        "go/pkg/mod/cache/download/github.com",
        "go/pkg/mod/cache/download/golang.org/x",
        "go/pkg/mod/cache/download/golang.org/toolchain",
        "go/pkg/mod/cache/download/sumdb",
        "go/pkg/mod/cache/vcs",
        "go/pkg/mod/github.com",
        "go/pkg/mod/golang.org/x",
        "go/pkg/mod/golang.org/toolchain@v0.0.1-go1.25.10.linux-amd64",
    ];
    let files = ["go/pkg/mod/cache/lock"];
    let spec = built(Program::Go, "/usr/bin/go", &dirs, &files);
    let want = [
        "go/pkg/mod/github.com",
        "go/pkg/mod/golang.org/x",
        "go/pkg/mod/cache/download/github.com",
        "go/pkg/mod/cache/download/golang.org/x",
        "go/pkg/mod/cache/download/sumdb",
        "go/pkg/mod/cache/vcs",
        "go/pkg/mod/cache/lock",
    ];
    assert_eq!(written(&spec), want);
}

#[test]
fn a_go_cache_without_golang_org_gets_no_place_to_make_it_in() {
    let dirs = ["go/pkg/mod/cache/download/github.com"];
    let spec = built(Program::Go, "/usr/bin/go", &dirs, &[]);
    assert_eq!(written(&spec), dirs);
}

// A cache that is a link leads where the user keeps that cache, not anywhere.
#[test]
fn a_cache_linked_to_something_else_is_not_granted() {
    let l = layout(Program::Cargo, "/usr/bin/cargo");
    let linked = |to: &'static str| {
        move |p: &Path| {
            if p == Path::new("/home/u/.cache/pip") {
                Some(PathBuf::from(to))
            } else {
                None
            }
        }
    };
    let spec = toolchain_spec(&l, &linked("/home/u/tools")).unwrap();
    assert_eq!(written(&spec), Vec::<String>::new());
    let spec = toolchain_spec(&l, &linked("/mnt/disk/pip")).unwrap();
    assert!(spec.rw.contains(&PathBuf::from("/mnt/disk/pip")));
    let mut spec = JailSpec::default();
    let (home, cargo) = (Path::new("/home/u"), Path::new("/home/u/.cargo"));
    assert_eq!(
        private_grants(
            &mut spec,
            Path::new(TMP),
            home,
            cargo,
            &linked("/home/u/tools")
        ),
        Vec::<PathBuf>::new()
    );
}

#[test]
fn no_tool_writes_hooks_bins_or_what_cannot_be_listed() {
    let dirs = [
        ".cache/pre-commit",
        ".bun/bin",
        ".yarn/bin",
        ".cargo/bin",
        "go/pkg/mod/golang.org",
    ];
    let spec = built(Program::Cargo, "/usr/bin/cargo", &dirs, &[]);
    assert_eq!(written(&spec), Vec::<String>::new());
    // Without a listing nothing is assumed about what a folder holds.
    let exist = [
        "/home/u/.local/share/pnpm/store",
        "/home/u/go/pkg/mod/cache",
    ];
    let spec = build(&layout(Program::Go, "/usr/bin/go"), &exist).unwrap();
    assert_eq!(written(&spec), Vec::<String>::new());
}

// A link can lead a narrow grant out of the cache it belongs to, where no
// private folder would cover it: a contained run keeps no shared grant at all.
#[test]
fn a_contained_run_keeps_no_grant_on_the_user_s_caches() {
    let mut spec = JailSpec {
        rw: paths(&[
            TMP,
            "/home/u/data/npm/_cacache",
            "/home/u/data/gomod/github.com",
        ]),
        rw_files: paths(&["/dev/null", "/home/u/data/gomod/cache/lock"]),
        ..JailSpec::default()
    };
    let resolve = |path: &Path| match path.to_str()? {
        "/home/u/.npm" => Some(p("/home/u/data/npm")),
        "/home/u/go/pkg/mod" => Some(p("/home/u/data/gomod")),
        "/home/u/.cache/pip" => Some(path.to_path_buf()),
        _ => None,
    };
    let (home, cargo) = (Path::new("/home/u"), Path::new("/home/u/.cargo"));
    let granted = private_grants(&mut spec, Path::new(TMP), home, cargo, &resolve);
    assert_eq!(granted, paths(&["/home/u/.cache/pip"]));
    assert_eq!(spec.rw, paths(&[TMP, "/home/u/.cache/pip"]));
    assert_eq!(spec.rw_files, paths(&["/dev/null"]));
}

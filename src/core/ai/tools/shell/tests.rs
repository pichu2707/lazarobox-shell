use std::path::Path;

use serde_json::json;

use super::*;
use crate::core::ai::config::Task;
use crate::core::ai::orchestra::Toolset;
use crate::core::ai::tools::allow::Program;
use crate::core::ai::tools::exec::Verb;
use crate::core::ai::tools::registry::{Family, FamilySet};
use crate::core::ai::tools::{ToolError, parse_call_in, registry_with, servers};

// Spec (background-commands, "The tool and who has it"): nothing holds the
// family yet, and a worker or the coordinator never will.
#[test]
fn no_toolset_holds_the_shell_family() {
    let kinds = Task::ALL.into_iter().map(Toolset::for_kind);
    let toolsets = kinds.chain([Toolset::Orchestrator, Toolset::Simple]);
    for toolset in toolsets {
        assert!(!toolset.families().contains(Family::Shell), "{toolset:?}");
        let capped = toolset.capped(FamilySet::ALL.with(Family::Shell));
        assert!(!capped.contains(Family::Shell), "{toolset:?}");
    }
    assert!(!FamilySet::ALL.contains(Family::Shell));
    assert!(!FamilySet::LEGACY.contains(Family::Shell));
}

// A chat with Exec on and a working jail holds `run_shell` in the place of
// `run_command`; every other set keeps what it had.
#[test]
fn a_set_with_the_shell_family_offers_run_shell_and_not_run_command() {
    let shell = FamilySet::ALL.with(Family::Shell);
    let none = servers::Qualified::default();
    let names = |set| -> Vec<String> {
        registry_with(&[], set)
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    let parse = |name, set| parse_call_in(name, &json!({"command": "ls"}), &none, set);
    assert!(names(shell).contains(&"run_shell".to_owned()));
    assert!(!names(shell).contains(&"run_command".to_owned()));
    assert!(names(FamilySet::ALL).contains(&"run_command".to_owned()));
    assert!(!names(FamilySet::ALL).contains(&"run_shell".to_owned()));
    assert_eq!(parse("run_command", shell), Err(ToolError::UnknownTool));
    assert_eq!(
        parse("run_shell", FamilySet::ALL),
        Err(ToolError::UnknownTool)
    );
    let call = parse_call_in(
        "run_shell",
        &json!({"command": "make", "cwd": "", "timeout_secs": 30}),
        &none,
        shell,
    );
    assert_eq!(
        call,
        Ok(crate::core::ai::tools::Call::RunShell {
            command: "make".into(),
            cwd: None,
            timeout_secs: Some(30),
        })
    );
}

#[test]
fn run_in_pane_is_described_as_the_narrow_tool_beside_run_shell() {
    let described = |set| {
        registry_with(&[], set)
            .into_iter()
            .find(|t| t.name == "run_in_pane")
            .map(|t| t.description)
            .unwrap()
    };
    let beside = "Run a shell command in the user's visible terminal pane, only when it needs a \
        real terminal: sudo, a password, an interactive program, docker or ssh, or moving the \
        user's pane to a folder. For any other command call run_shell. The user approves it with \
        one key (a read-only command may run at once) and you receive its output. If a command \
        asks for a password, the user types it in the pane and you never see it.";
    assert_eq!(described(FamilySet::ALL.with(Family::Shell)), beside);
    assert!(described(FamilySet::ALL).contains("Never print a command"));
}

#[test]
fn the_definition_is_the_pinned_one() {
    let set = FamilySet::EMPTY.with(Family::Shell);
    let tools = registry_with(&[], set);
    let [tool] = tools.as_slice() else {
        panic!("{tools:?}")
    };
    assert_eq!(tool.name, "run_shell");
    assert_eq!(
        tool.description,
        "Run one shell command line in the project folder, in the background, and receive its output. Use it for tests, builds, installs and file commands. The user approves it with one key (a read-only command may run at once). Never print a command for the user to copy or run: call this tool instead. It has no terminal and takes no input; a folder change does not last between calls."
    );
    assert_eq!(tool.schema["required"], json!(["command"]));
    let names: Vec<&String> = tool.schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(names, ["command", "cwd", "timeout_secs"]);
}

fn refusal(command: &str) -> Option<Refusal> {
    check_text(command).err()
}

// Spec (background-commands, "What runs is what is shown").
#[test]
fn shell_syntax_on_one_line_is_accepted() {
    for command in [
        "cargo test",
        "printf 'b\\na\\n' | sort > out.txt && cat out.txt",
        "ls *.rs || true; echo done",
        "echo \"$(git rev-parse HEAD)\" >> log 2>&1",
        "echo `date`",
        "echo \"$(echo '\"')\"",
        "echo \"a'b\" 'c\"d' e\\'f",
        "echo $'it\\'s'",
        "ls # it's a comment",
        "echo a#'b'",
        "wc -l <<< word",
        "echo '<<EOF' \"<<\"",
        "mkdir -p a/{b,c}",
    ] {
        assert_eq!(refusal(command), None, "{command:?}");
    }
    assert_eq!(refusal(&"a".repeat(4096)), None);
}

#[test]
fn each_refusal_has_its_own_text() {
    for (command, want) in [
        ("", Refusal::Empty),
        ("   ", Refusal::Empty),
        ("ls\nrm -rf .", Refusal::Newline),
        ("ls\r", Refusal::Newline),
        ("ls\n", Refusal::Newline),
        ("ls\u{2028}", Refusal::Invisible),
        ("ls\t-l", Refusal::Control),
        ("ls \u{1b}[2J", Refusal::Control),
        ("ls\0", Refusal::Control),
        ("ls\u{85}", Refusal::Control),
        ("ls \u{202e}txt", Refusal::Invisible),
        ("ls\u{a0}-l", Refusal::Invisible),
        ("l\u{200b}s", Refusal::Invisible),
        ("ls \u{3164}", Refusal::Invisible),
        ("cat <<EOF", Refusal::Heredoc),
        ("cat<<-'EOF'", Refusal::Heredoc),
        ("echo \"$(cat <<EOF)\"", Refusal::Heredoc),
        ("echo `cat <<EOF`", Refusal::Heredoc),
        ("echo 'a", Refusal::Quotes),
        ("echo \"a", Refusal::Quotes),
        ("echo `a", Refusal::Quotes),
        ("echo $'a\\'", Refusal::Quotes),
        ("echo \"$(echo ')\"", Refusal::Quotes),
    ] {
        assert_eq!(refusal(command), Some(want), "{command:?}");
    }
    assert_eq!(refusal(&"a".repeat(4097)), Some(Refusal::TooLong));
    let all = [
        Refusal::Empty,
        Refusal::TooLong,
        Refusal::Newline,
        Refusal::Control,
        Refusal::Invisible,
        Refusal::Heredoc,
        Refusal::Quotes,
    ];
    let texts: std::collections::HashSet<_> = all.iter().map(|r| r.text()).collect();
    assert_eq!(texts.len(), all.len());
    assert!(texts.iter().all(|text| text.is_ascii()));
}

fn judge(command: &str, local: bool, cwd: &str) -> Result<Classified, Refusal> {
    let place = Place {
        home: Path::new("/home/u"),
        root: Path::new("/home/u/p"),
        cwd: Path::new(cwd),
    };
    let scripts = ["build", "test", "release"].map(String::from);
    let _ = local;
    classify(command, &place, &scripts)
}

fn class(command: &str) -> Class {
    judge(command, false, "")
        .unwrap_or_else(|why| panic!("{command:?}: {why:?}"))
        .class
}

fn listed(program: Program, args: &[&str]) -> Class {
    let args = args.iter().map(|a| (*a).to_owned()).collect();
    Class::Listed { program, args }
}

// Spec (background-commands, "Classes and approval").
#[test]
fn each_command_gets_its_class() {
    for (command, verb) in [
        ("pwd", Verb::Pwd),
        ("ls -la src", Verb::Ls),
        ("tree -L 2", Verb::Tree),
        ("grep -rn 'fn main' src", Verb::Grep),
        ("rg -n TODO", Verb::Rg),
        ("find src -name Cargo.toml", Verb::Find),
        ("cat Cargo.toml", Verb::Cat),
        ("head -n 5 src/lib.rs", Verb::Head),
        ("tail -20 src/lib.rs", Verb::Tail),
        ("wc -l src/lib.rs", Verb::Wc),
        ("git status --short", Verb::GitStatus),
        ("git --no-pager log -n 5", Verb::GitLog),
        ("git --no-pager diff --stat", Verb::GitDiff),
        ("git --version", Verb::Version),
        ("cat /home/u/p/src/lib.rs", Verb::Cat),
        ("cat ~/p/src/lib.rs", Verb::Cat),
    ] {
        let got = class(command);
        assert!(
            matches!(got, Class::ReadOnly { verb: v, .. } if v == verb),
            "{command:?}: {got:?}"
        );
    }
    assert_eq!(class("cargo test"), listed(Program::Cargo, &["test"]));
    assert_eq!(
        class("cargo test --bail=2 -- --nocapture"),
        listed(Program::Cargo, &["test", "--bail=2", "--", "--nocapture"])
    );
    assert_eq!(
        class("npm run build"),
        listed(Program::Npm, &["run", "build"])
    );
    assert_eq!(
        class("python3 -m pytest -x"),
        listed(Program::Python3, &["-m", "pytest", "-x"])
    );
    for command in [
        // Shell syntax of any kind.
        "git status; ls",
        "cargo test && cargo publish",
        "ls > out",
        "ls $HOME",
        "echo $(id)",
        "cargo test 'a b'",
        "cargo test ~",
        // A "read-only" program made to write or run something.
        "find . -delete",
        "find . -exec rm {} +",
        "find . -execdir sh -c x",
        "find . -fprint out",
        "find . -ok rm x",
        "sort -o out in",
        "sort in",
        "uniq in out",
        "git -c core.pager=x status",
        "git -C sub status",
        "git --no-pager diff --ext-diff --stat",
        "git --no-pager log -n 5 --output=x",
        "git \"status\"",
        "rg --pre cat x",
        "rg -z x",
        "rg --hidden x",
        "env",
        "env rm x",
        "xargs rm",
        "sed -n p x",
        "sed w out",
        "tree -o out",
        "tail -f x",
        // Assignments, paths to a program, quoting, look-alikes.
        "FOO=1 ls",
        "FOO=1 cargo test",
        "/bin/ls",
        "./ls",
        "'ls'",
        "\\ls",
        "l\\s",
        "LS",
        "l\u{0455}",
        "\u{0441}at x",
        "ls  -l",
        " ls",
        "ls ",
        // Secrets ask, even inside the project.
        "cat .env",
        "grep x sub/.env.local",
        "cat .git/config",
        "head server.key",
        // Not on the run_command table.
        "cargo publish",
        "cargo fmt",
        "cargo test --config=x",
        "cargo test ../x",
        "npm run deploy",
        "npm install left-pad",
        "make",
        "rm -rf target",
        "git commit -m x",
    ] {
        assert_eq!(class(command), Class::Free, "{command:?}");
    }
}

// In the jail, a chat in `run` reads alone on every engine.
#[test]
fn every_engine_reads_alone_what_only_reads() {
    for command in [
        "cat x",
        "head -5 x",
        "tail -n 3 x",
        "less -N x",
        "ls -la",
        "eza -la src",
        "bat -p x",
        "rg -n TODO",
        "grep -rn TODO src",
        "fd rs src",
        "fd -e rs main",
        "find src -name Cargo.toml",
        "wc -l x",
        "diff -u a b",
        "jq -r .name package.json",
        "git status",
        "git status -sb",
        "git log --oneline -n 5",
        "git log -p -3",
        "git diff",
        "git diff --cached --stat",
        "git diff HEAD src",
        "git show",
        "git show HEAD --stat",
        "git branch",
        "git branch -a",
        "git --no-pager log -n 5 -p",
        "cat x | wc -l",
        "git log --oneline | head -5",
        "rg -n TODO src | grep -v test | wc -l",
        "jq '.a.b' x.json",
        "ls | wc -l",
    ] {
        for local in [true, false] {
            let got = judge(command, local, "").unwrap();
            assert!(
                matches!(got.class, Class::ReadOnly { .. }),
                "{command:?} local={local}: {:?}",
                got.class
            );
            assert!(got.may_run_unasked(), "{command:?}");
        }
    }
}

// What writes, runs something or reads a secret is not a read, piped or not.
#[test]
fn what_only_looks_like_a_read_asks() {
    for command in [
        "cat x | sh",
        "cat x | tee y",
        "cat x | xargs rm",
        "ls || rm x",
        "ls |& cat",
        "cat x |",
        "| cat x",
        "cat x > y",
        "cat .env | wc -l",
        "ls | cat .env",
        "diff .env a",
        "jq . .env",
        "jq env x.json",
        "jq '$ENV' x.json",
        "jq 'include \"m\"; .' x.json",
        "fd -x rm",
        "fd a -X rm",
        "less +F x",
        "bat --pager=sh x",
        "eza -R",
        "git branch new",
        "git branch -D old",
        "git branch --edit-description",
        "git diff --ext-diff",
        "git diff --output=x",
        "git diff --no-index a b",
        "git log --output=x",
        "git show --textconv",
        "git stash list",
        "sort x",
    ] {
        let got = judge(command, false, "");
        assert!(
            got.as_ref().map_or(true, |c| !c.may_run_unasked()),
            "{command:?}: {got:?}"
        );
    }
    // Outside the project a single read is refused; in a pipe it asks.
    let outside = judge("diff /etc/hosts a", false, "");
    assert_eq!(outside, Err(Refusal::OutsideRead));
    let piped = judge("ls | diff /etc/hosts a", false, "").unwrap();
    assert!(!piped.may_run_unasked());
}

// A revision and a quoted filter hold characters that no shell acts on.
#[test]
fn a_revision_or_a_quoted_jq_filter_reads_alone() {
    for command in [
        "git diff HEAD~1",
        "git diff HEAD^",
        "git diff HEAD~3..HEAD",
        "git diff main...HEAD",
        "git diff HEAD^2~1 src",
        "git log main..HEAD --oneline",
        "git show HEAD~2 --stat",
        "git log feat/x-1.2..HEAD^ | head -5",
        "jq '.a | .b' x.json",
        "cat x.json | jq '.a|.b|.c'",
    ] {
        let got = judge(command, false, "").unwrap();
        assert!(got.may_run_unasked(), "{command:?}: {:?}", got.class);
    }
    for command in [
        "git diff HEAD~x",
        "git diff ~1",
        "git diff ^HEAD",
        "git diff HEAD~1:.env",
        "git diff HEAD~1 .env",
        "git diff HEAD^{tree}",
        "git diff HEAD^;rm x",
        "git diff HEAD~1&",
        "git diff $HEAD~1",
        "git diff HEAD~1 ~/../x",
        "git diff ../a..b",
        "git diff ../a",
        "cat src^",
        "ls HEAD~1",
        "git diff x=~/a",
        "jq .a|sh x",
        "jq .a|.b x.json",
        "jq \".a | .b\" x.json",
        "jq '.a | .b x.json",
        "jq '.a | env' x.json",
        "jq '.a' x.json | sh",
        "rg 'a|b' src",
        "cat 'a|b'",
    ] {
        let got = judge(command, false, "");
        assert!(
            got.as_ref().map_or(true, |c| !c.may_run_unasked()),
            "{command:?}: {got:?}"
        );
    }
}

// Whether text is printed is read from the flags the grammar took, not from
// the words of the line.
#[test]
fn only_a_parsed_summary_flag_keeps_git_from_printing_text() {
    for (command, prints) in [
        ("git log -pp", true),
        ("git log -ppp -n 1", true),
        ("git log --stat -p", true),
        ("git show -s", false),
        ("git show 'x --stat y'", true),
        ("git diff 'a --name-only b'", true),
        ("git log 'x -p y'", false),
        ("git show --stat", false),
    ] {
        let got = judge(command, false, "").unwrap();
        let goes = got.unasked().unwrap().clear(&Fails("history")).is_some();
        assert_eq!(goes, !prints, "{command}");
    }
}

// A name in a revision must be a ref, which only the disk can say.
#[test]
fn a_revision_by_name_asks_the_disk_for_the_ref() {
    for (command, needs) in [
        ("git show HEAD", false),
        ("git diff HEAD~3..HEAD", false),
        ("git diff main...HEAD", true),
        ("git show abcd1234~1", true),
        ("git show v1.0-3-gabcd123^", true),
        ("git show ORIG_HEAD^", true),
    ] {
        let got = judge(command, false, "").unwrap();
        let goes = got.unasked().unwrap().clear(&Fails("refs")).is_some();
        assert_eq!(goes, !needs, "{command}");
    }
}

// Every way git takes an object that is not a ref asks.
#[test]
fn an_object_named_any_other_way_asks() {
    for command in [
        "git show @",
        "git show :0:a",
        "git show :/fix",
        "git show HEAD:a",
        "git show @{1}",
        "git show stash@{0}",
        "git show HEAD^{/fix}",
        "git log -g",
        "git log --reflog -p",
        "git log -S x",
        "git log -L 1,2:a",
        "git log -W",
        "git log -c",
        "git log -m -p",
        "git log --cc",
        "git log --raw -p",
        "cat .git/logs/HEAD",
        "bat .git/logs/HEAD",
        "grep x .git/packed-refs",
        "head .git/HEAD",
    ] {
        let got = judge(command, false, "");
        assert!(
            got.as_ref().map_or(true, |c| !c.may_run_unasked()),
            "{command:?}: {got:?}"
        );
    }
}

#[test]
fn the_everyday_forms_read_alone() {
    for command in ["git log --oneline | sort", "cat a | sort -rn"] {
        let got = judge(command, false, "").unwrap();
        assert!(got.may_run_unasked(), "{command:?}: {:?}", got.class);
    }
    for command in [
        "sort a",
        "cat a | sort -o b",
        "cat a | sort b",
        "git log | sort -T x",
    ] {
        let got = judge(command, false, "").unwrap();
        assert!(!got.may_run_unasked(), "{command:?}");
    }
}

// With `--` git takes the word before it for a revision, whatever file has
// its name, so such a line asks. So does one that cuts a secret from the name
// that masks it.
#[test]
fn a_bare_dash_dash_or_a_reshaping_of_text_asks() {
    for command in [
        "git diff -- src/a",
        "git log -p -- a",
        "git show x --",
        "git show ORIG_HEAD --",
        "git log --oneline -- a",
        "grep -o x a",
        "grep -no x a",
        "grep --only-matching x a",
        "rg -o x",
        "cat a | grep -o x",
        "jq '@base64' x.json",
        "jq '.a | @sh' x.json",
    ] {
        let got = judge(command, false, "");
        assert!(
            got.as_ref().map_or(true, |c| !c.may_run_unasked()),
            "{command:?}: {got:?}"
        );
    }
}

// `jq -r` is raw output: only grep reads `-r` as a walk of folders.
#[test]
fn jq_raw_output_searches_no_folder() {
    let searched = |command: &str| match judge(command, false, "").unwrap().class {
        Class::ReadOnly { targets, .. } => targets.iter().any(|t| t.searched),
        other => panic!("{command}: {other:?}"),
    };
    assert!(!searched("jq -r .a x.json"));
    assert!(searched("grep -r a src"));
}

// A program that reads the disk whatever is piped into it is checked as ever.
#[test]
fn not_every_piped_command_reads_its_input() {
    let walks = |command: &str| match judge(command, false, "").unwrap().class {
        Class::ReadOnly { targets, .. } => targets.iter().any(|t| t.searched),
        other => panic!("{command}: {other:?}"),
    };
    for command in ["cat x | find .", "cat x | grep -r a", "cat x | fd a"] {
        assert!(walks(command), "{command}");
    }
    for command in ["cat x | grep a", "cat x | rg a", "cat x | wc -l"] {
        assert!(!walks(command), "{command}");
    }
}

// The history holds the text of files that are gone, secrets among them.
#[test]
fn a_git_command_that_prints_file_text_asks_the_disk_about_the_history() {
    for (command, prints) in [
        ("git diff", true),
        ("git diff --stat", false),
        ("git diff --name-only", false),
        ("git show", true),
        ("git show HEAD --stat", false),
        ("git log", false),
        ("git log -p", true),
        ("git log --patch -n 2", true),
        ("git status", false),
        ("git log --oneline | head -5", false),
        ("git diff | head -5", true),
    ] {
        let got = judge(command, false, "").unwrap();
        let goes = got.unasked().unwrap().clear(&Fails("history")).is_some();
        assert_eq!(goes, !prints, "{command}");
    }
}

// No metacharacter, wherever it is put, leaves a command without a prompt.
#[test]
fn any_shell_metacharacter_gives_free() {
    let samples = [
        "ls -l src",
        "cat a.txt",
        "git status",
        "cargo test",
        "npm run build",
    ];
    let meta = [
        ";", "&", "&&", "|", "||", "<", ">", ">>", "(", ")", "$", "$(x)", "${x}", "`", "\\", "{",
        "}", "{a,b}", "*", "?", "[", "]", "!", "#", "^", "'", "\"",
    ];
    for sample in samples {
        assert!(!matches!(class(sample), Class::Free), "{sample}");
        for at in 0..=sample.len() {
            for c in meta {
                let command = format!("{}{c}{}", &sample[..at], &sample[at..]);
                if let Ok(got) = judge(&command, false, "") {
                    assert_eq!(got.class, Class::Free, "{command:?}");
                }
            }
        }
    }
}

#[test]
fn sudo_and_a_lone_cd_have_their_own_texts() {
    for command in [
        "sudo ls",
        "ls && sudo rm x",
        "FOO=1 sudo ls",
        "env sudo ls",
        "echo $(sudo ls)",
        "echo `sudo ls`",
        "(sudo ls)",
        "if true; then sudo ls; fi",
        "'sudo' ls",
        "s\\udo ls",
        "/usr/bin/sudo ls",
        "2>log sudo ls",
    ] {
        assert_eq!(check_text(command), Err(Refusal::Sudo), "{command:?}");
    }
    for command in ["rg sudo src", "echo sudo", "cargo test sudo", "ls # ; sudo"] {
        assert!(check_text(command).is_ok(), "{command:?}");
    }
    for command in ["cd", "cd src", "cd ..", "cd \"a b\""] {
        assert_eq!(check_text(command), Err(Refusal::LoneCd), "{command:?}");
    }
    for command in ["cd src && ls", "cd src > log", "cd $(pwd)", "FOO=1 cd x"] {
        assert_eq!(check_text(command), Ok(()), "{command:?}");
    }
    let texts = [Refusal::Sudo, Refusal::LoneCd].map(Refusal::text);
    assert!(texts[0].contains("run_in_pane"), "{}", texts[0]);
    assert!(texts[1].contains("cwd") && texts[1].contains("run_in_pane"));
}

#[test]
fn a_read_outside_the_project_has_its_own_text() {
    for (command, cwd) in [
        ("cat /etc/passwd", ""),
        ("ls ..", ""),
        ("ls ../..", "src"),
        ("cat ~/.ssh/id_rsa", ""),
        ("cat ~/other/x", ""),
        ("ls ~", ""),
        ("rg x /home/u", ""),
        ("find / -name x", ""),
        ("head /home/u/p-2/x", ""),
        ("grep x src/../../y", ""),
    ] {
        assert_eq!(
            judge(command, false, cwd),
            Err(Refusal::OutsideRead),
            "{command:?}"
        );
    }
    assert!(matches!(
        judge("ls ..", false, "src").unwrap().class,
        Class::ReadOnly { verb: Verb::Ls, .. }
    ));
    // Not read-only: it asks, so it is not answered here.
    assert_eq!(class("cat /etc/passwd | wc"), Class::Free);
    let text = Refusal::OutsideRead.text();
    assert!(text.contains("read_file"), "{text}");
}

#[test]
fn classify_refuses_what_the_text_check_refuses() {
    assert_eq!(judge("ls\nls", false, ""), Err(Refusal::Newline));
    assert_eq!(judge("ls 'a", false, ""), Err(Refusal::Quotes));
}

fn marks(command: &str) -> (bool, bool, bool, bool) {
    let e = judge(command, false, "").unwrap().effects;
    (e.adds_package, e.deletes, e.publishes, e.reads_github)
}

// What a later run-mode rule asks about. A mark is a reason to ask.
#[test]
fn marks_say_a_new_package_a_delete_a_publish_and_a_github_read() {
    const NONE: (bool, bool, bool, bool) = (false, false, false, false);
    for command in [
        "cargo test",
        "cargo test push rm",
        "npm install",
        "npm ci",
        "bun install",
        "cargo build && ls",
        "git add . && cargo test",
        "mkdir a && cp b a/",
        "ls",
        "rg push src",
    ] {
        assert_eq!(marks(command), NONE, "{command:?}");
    }
    for command in [
        "bun add left-pad",
        "npm install left-pad",
        "npm i -D left-pad",
        "pnpm add x",
        "yarn add x",
        "cargo add serde",
        "cargo install ripgrep",
        "pip install requests",
        "python3 -m pip install requests",
        "uv add x",
        "go get example.com/x",
        "brew install jq",
        "npx create-thing",
        "bunx x",
        "pnpm dlx x",
        "sh -c 'npm i x'",
        "cd web && npm install x",
    ] {
        assert!(marks(command).0, "{command:?}");
    }
    for command in [
        "rm x",
        "rm -rf target",
        "/bin/rm x",
        "r\\m x",
        "r\"\"m x",
        "rmdir a",
        "unlink a",
        "shred a",
        "find . -delete",
        "find . -exec rm {} +",
        "ls | xargs rm",
        "git clean -fd",
        "git rm x",
        "cargo clean",
        "rsync -a --delete a/ b/",
        "sh -c 'rm -rf x'",
        "echo $(rm x)",
    ] {
        assert!(marks(command).1, "{command:?}");
    }
    for command in [
        "git push",
        "git -C sub push origin main",
        "cargo publish",
        "npm publish",
        "bun publish",
        "gh pr create",
        "docker push x",
        "twine upload dist/x",
        "vercel deploy",
        "cargo test && cargo publish",
        "bash -c \"git push\"",
    ] {
        assert!(marks(command).2, "{command:?}");
    }
    for command in [
        "curl https://api.github.com/repos/a/b/issues",
        "curl -s https://raw.githubusercontent.com/a/b/main/README.md",
        "wget github.com/a/b",
        "gh issue view 1",
    ] {
        assert!(marks(command).3, "{command:?}");
    }
}

#[test]
fn letters_of_another_alphabet_are_marked() {
    let other = |command| judge(command, false, "").unwrap().non_latin;
    assert!(other("\u{0441}at x"));
    assert!(other("curl https://g\u{0456}thub.com"));
    assert!(!other("cat canci\u{f3}n.txt"));
    assert!(!other("ls"));
}

// A `#` bash does not read as a comment hides nothing from the checks.
#[test]
fn a_hash_that_starts_no_comment_hides_nothing() {
    for command in [
        "echo ${x:- #}; sudo -V",
        "echo $(true)#; sudo -V",
        "echo `true`#; sudo -V",
        "echo `# x`; sudo ls",
        "[[ a == \" #\" ]]; sudo ls",
    ] {
        assert_eq!(check_text(command), Err(Refusal::Sudo), "{command:?}");
    }
    assert_eq!(refusal("echo ${x:- #} <<EOF"), Some(Refusal::Heredoc));
    assert_eq!(refusal("echo ${x:- #} 'open"), Some(Refusal::Quotes));
    assert!(marks("echo ${x// #/}; npm i evil").0);
    assert!(marks("(( 1 # )); rm x").1);
    assert_eq!(refusal("echo `ls # it's` x"), None);
}

fn unasked(command: &str) -> bool {
    judge(command, false, "")
        .unwrap_or_else(|why| panic!("{command:?}: {why:?}"))
        .may_run_unasked()
}

// The owner's rule in `run` mode: only reading and work on what the project
// already declares runs without `y`.
#[test]
fn only_reading_and_declared_work_may_run_unasked() {
    for command in [
        "ls src",
        "cargo build --release",
        "cargo test -p x -- --nocapture",
        "cargo check",
        "cargo clippy --all-targets -- -D warnings",
        "cargo fmt --check",
        "cargo fmt --all -- --check",
        "npm test",
        "npm run build",
        "npm install",
        "npm ci --ignore-scripts --prefer-offline",
        "pnpm install --frozen-lockfile",
        "yarn test",
        "bun test",
        "bun install",
        "bun run test",
        "cargo test -p x --features a,b --locked --offline -q name::inner",
        "cargo build --workspace --all-targets --all-features --lib --bins --tests -v",
        "cargo test -- --nocapture --test-threads=4 --ignored --exact",
        "cargo test -p push && cargo build",
        "go build ./...",
        "go test -v -run=TestX ./pkg",
        "go vet .",
        "pytest -q -k name tests",
        "python3 -m pytest -x",
        "cargo fmt --check && cargo clippy && cargo test",
    ] {
        assert!(unasked(command), "{command:?}");
    }
    for command in [
        // Runs the program, or a script of another name.
        "cargo run",
        "cargo doc",
        "npm run release",
        "npm run deploy",
        "bun run release",
        // Words handed to a script.
        "npm test -- --push",
        "npm run build -- --force",
        // Writes or deletes beyond the work itself.
        "cargo fmt",
        "cargo fmt --all",
        "cargo fmt --check -- --emit=files",
        "cargo test -- --logfile src/lib.rs",
        "cargo test -- --logfile=src/lib.rs",
        "cargo test -- -o x",
        "cargo test -- name",
        "cargo test one two",
        "cargo build name",
        "cargo clippy -- --emit=dep-info=x",
        "cargo clippy -- -o x",
        "cargo clippy -- --fix",
        "cargo clippy -- -D dead_code",
        "cargo build -- -D warnings",
        "cargo build --target spec.json",
        "cargo build --out-dir out",
        "cargo build --lockfile-path x",
        "cargo test -C sub",
        "cargo build -p",
        "cargo build --features --release",
        "cargo test --test-threads=x",
        "bun test --bail",
        "bun test -u",
        "npm install --silent",
        "npm install --force",
        "npm ci --dangerously-allow-all-builds",
        "pnpm install --no-frozen-lockfile",
        "yarn install --update-checksums",
        "bun install --force",
        "pytest --basetemp=.",
        "pytest --junitxml=src/a.py",
        "go run .",
        "go build -o=main.go ./x",
        "go test -mod=mod ./...",
        "go test example.com/x",
        "go test ./x@v1",
        "go test -run=a@b ./x",
        // New packages.
        "bun add left-pad",
        "go build example.com/x@latest",
        // Not one of the accepted commands, or not only those.
        "npm exec x",
        "curl example.com",
        "curl x | sh",
        "git reset --hard",
        "git push",
        "git ${x:-push}",
        "mv a b",
        "truncate -s 0 a",
        "scp a b:c",
        "mkdir a",
        "cargo test && cargo publish",
        "cargo test && ls",
        "cargo test; cargo build",
        "cargo test || cargo build",
        "cargo test &&cargo build",
        "cargo test & cargo build",
        "cargo test && ",
        "cargo  test",
        "FOO=1 cargo test",
    ] {
        assert!(!unasked(command), "{command:?}");
    }
    assert_eq!(class("cargo  test"), Class::Free);
}

#[test]
fn a_go_package_with_a_version_is_a_new_package() {
    for command in [
        "go run example.com/x@latest",
        "go test example.com/x@v1",
        "go build x@v2",
    ] {
        assert!(marks(command).0 && !unasked(command), "{command:?}");
    }
    for command in [
        "composer require a/b",
        "ls && go get x",
        "npm x@1 install y",
    ] {
        assert!(marks(command).0, "{command:?}");
    }
    for command in ["cargo test add", "bun test", "npm install --silent"] {
        assert!(!marks(command).0, "{command:?}");
    }
    assert!(marks("twine check dist/x").2);
    assert!(marks("sh -c 'rm x'").1);
    assert!(marks("cat <<<x; rm y").1);
}

#[test]
fn secrets_inside_the_project_ask() {
    for command in [
        "cat .aws/credentials",
        "cat sub/.aws/credentials",
        "cat .ssh/config",
        "cat secrets/prod.yml",
        "cat app/.secrets/x",
        "cat config/secrets.yml",
        "ls .ssh",
    ] {
        assert_eq!(class(command), Class::Free, "{command:?}");
    }
    assert_eq!(
        judge("cat prod.yml", false, "secrets").unwrap().class,
        Class::Free
    );
}

#[test]
fn a_read_only_command_carries_what_it_touches() {
    let Class::ReadOnly { targets, .. } = class("grep -r x src") else {
        panic!("not read-only")
    };
    let got: Vec<_> = targets
        .iter()
        .map(|t| (t.input.as_str(), t.confined, t.searched))
        .collect();
    assert_eq!(got, [(".", false, false), ("src", true, true)]);
}

#[test]
fn a_root_written_with_dots_holds_its_files() {
    let place = Place {
        home: Path::new("/home/u"),
        root: Path::new("/home/u/x/../p"),
        cwd: Path::new(""),
    };
    let got = classify("cat /home/u/p/a", &place, &[]).unwrap();
    assert!(matches!(got.class, Class::ReadOnly { .. }));
}

#[test]
fn sudo_behind_a_simple_prefix_is_still_said() {
    for command in [
        "command sudo ls",
        "exec sudo ls",
        "nice sudo ls",
        "nice -n 5 sudo ls",
        "env -i sudo ls",
        "env FOO=1 sudo ls",
        "time -p sudo ls",
        "nohup sudo ls",
        "2>&1 sudo ls",
        ">|log sudo ls",
        "&>log sudo ls",
        ">& log sudo ls",
    ] {
        assert_eq!(check_text(command), Err(Refusal::Sudo), "{command:?}");
    }
    for command in [
        "command -v sudo",
        "echo >| sudo",
        "echo >& sudo",
        "echo &> sudo",
        "echo &>log sudo",
        "rg -n sudo src",
        "echo \"$HOME\" \"$'\"",
    ] {
        assert_eq!(check_text(command), Ok(()), "{command:?}");
    }
}

#[test]
fn a_shift_has_its_own_text() {
    assert_eq!(refusal("echo $((1<<2))"), Some(Refusal::Shift));
    assert_eq!(refusal("(( x <<= 2 ))"), Some(Refusal::Shift));
    assert!(!Refusal::Shift.text().contains("write_file"));
}

// Each of these once changed nothing the other tests saw.
#[test]
fn the_text_check_reads_hashes_redirects_and_brackets_as_bash_does() {
    // A `#` inside a word starts no comment.
    assert_eq!(check_text("echo a#; sudo ls"), Err(Refusal::Sudo));
    assert_eq!(check_text("! sudo ls"), Err(Refusal::Sudo));
    // The word of `<<<` goes to the program, not to a file.
    assert!(marks("sh <<< 'rm x'").1);
    // A `)` closes a bracket only.
    assert_eq!(refusal("echo `case x in x) ls;; esac`"), None);
}

#[test]
fn marks_read_quoted_words_and_leave_other_commands_alone() {
    for command in ["sh -c 'true;rm x'", "sh -c 'x=$(rm y)'", "sh -c 'a|rm'"] {
        assert!(marks(command).1, "{command:?}");
    }
    assert!(!marks("make clean").1);
    for command in ["npm install --silent && ls", "cd a && npm install -D"] {
        assert!(!marks(command).0, "{command:?}");
    }
    // Declared work carries no mark, whatever its words are.
    let none = (false, false, false, false);
    assert_eq!(marks("cargo test push && cargo build"), none);
}

// M3 and M4: what goes unasked says what to check, the programs of a chain and
// a folder inside the project included.
#[test]
fn what_may_run_unasked_names_its_parts() {
    let kind = |command: &str| judge(command, false, "").unwrap().unasked();
    let chain = kind("cargo fmt --check && npm run build").unwrap();
    let Work::Parts(parts) = chain.work() else {
        panic!("{chain:?}")
    };
    let programs: Vec<Program> = parts.iter().map(|(program, _)| *program).collect();
    assert_eq!(programs, [Program::Cargo, Program::Npm]);
    let read = kind("cat a").unwrap();
    assert!(matches!(read.work(), Work::Read { .. }), "{read:?}");
    assert!(kind("cargo run").is_none());
    for cwd in ["..", "a/../.."] {
        assert!(
            judge("cargo test", false, cwd).unwrap().unasked().is_none(),
            "{cwd}"
        );
    }
}

// O-4: hosts are named in any case, and git's network verbs bring GitHub's
// text too.
#[test]
fn network_and_github_marks_see_what_fetches() {
    for command in [
        "curl https://GitHub.com/a",
        "git fetch",
        "git -C sub pull",
        "git ls-remote origin",
        "git submodule update",
        "GH api x",
    ] {
        assert!(marks(command).3, "{command:?}");
    }
    assert!(!marks("git status").3);
    let network = |command: &str| judge(command, false, "").unwrap().effects.network;
    for command in [
        "curl x",
        "wget x",
        "python3 x.py",
        "node x.js",
        "git clone u",
        "./x",
    ] {
        assert!(network(command), "{command:?}");
    }
    for command in ["touch a", "git status", "cargo test", "mkdir d && rm a"] {
        assert!(!network(command), "{command:?}");
    }
}

// O-3(b): these say what a build or an install runs.
#[test]
fn the_files_that_steer_a_build_are_build_files() {
    for name in [
        "rust-toolchain",
        "rust-toolchain.toml",
        "Cargo.lock",
        "clippy.toml",
        "pytest.ini",
        "setup.cfg",
        "tox.ini",
        "tests/conftest.py",
        "go.work",
        "go.sum",
        "jest.config.ts",
        "vite.config.js",
        "vitest.config.mts",
        "bunfig.toml",
        "pnpm-workspace.yaml",
        ".pnpmfile.cjs",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lockb",
        ".npmrc",
        ".yarnrc.yml",
        "binding.gyp",
        ".cargo/config.toml",
    ] {
        let path = std::path::Path::new(name);
        assert!(crate::core::ai::tools::paths::is_build_file(path), "{name}");
    }
}

// B-7.
#[test]
fn more_ways_to_reach_the_network_are_marked() {
    let judged = |command: &str| judge(command, false, "").unwrap().effects;
    for command in [
        "git remote update",
        "git archive --remote=x HEAD",
        "python3.11 x.py",
        "nodejs x.js",
        "aria2c x",
        "echo </dev/tcp/1.1.1.1/80",
        "npm view lodash",
        "cargo info serde",
        "docker pull x",
    ] {
        assert!(judged(command).network, "{command:?}");
    }
    for command in ["git remote update", "git archive --remote=x HEAD"] {
        assert!(judged(command).reads_github, "{command:?}");
    }
    for command in [
        "git remote -v",
        "git archive HEAD",
        "npm test",
        "cargo build",
    ] {
        assert!(!judged(command).network, "{command:?}");
    }
}

// B-5.
#[test]
fn settings_that_tools_load_as_code_are_build_files() {
    for name in [
        "webpack.config.js",
        "eslint.config.mjs",
        ".eslintrc",
        ".babelrc",
        ".mocharc.cjs",
        "tsconfig.json",
        "tsconfig.build.json",
        "GNUmakefile",
    ] {
        let path = std::path::Path::new(name);
        assert!(crate::core::ai::tools::paths::is_build_file(path), "{name}");
    }
}

// pytest imports a file it is given by name whatever it is called, so only a
// name it would collect by itself goes unasked.
#[test]
fn pytest_runs_unasked_only_what_it_would_collect() {
    for command in [
        "pytest",
        "pytest tests",
        "pytest tests/test_a.py",
        "pytest tests/a_test.py::TestX::test_y",
        "pytest -k release.py tests",
        "pytest -m slow tests/unit",
        "python3 -m pytest test_a.py",
    ] {
        assert!(unasked(command), "{command:?}");
    }
    for command in [
        "pytest release.py",
        "pytest tests/conftest.py",
        "pytest scripts/publish.py::main",
        "pytest 'release.py[x]'",
        "pytest -q deploy.py",
        "pytest -x test_a.py drop.py",
        "python3 -m pytest release.py",
        "pytest @args.txt",
        "pytest -k @args.txt",
        "pytest test_a/release.py",
    ] {
        assert!(!unasked(command), "{command:?}");
    }
}

/// A disk that says no to one check, by name.
struct Fails(&'static str);

impl DiskChecks for Fails {
    fn cwd(&self) -> bool {
        self.0 != "cwd"
    }
    fn links(&self, _: &[ReadTarget]) -> bool {
        self.0 != "links"
    }
    fn walk(&self, _: &[ReadTarget]) -> bool {
        self.0 != "walk"
    }
    fn git_config(&self, _: Verb) -> bool {
        self.0 != "git_config"
    }
    fn history(&self) -> bool {
        self.0 != "history"
    }
    fn refs(&self, _: &[String]) -> bool {
        self.0 != "refs"
    }
    fn script_bodies(&self, _: Program, _: &[String]) -> bool {
        self.0 != "script_bodies"
    }
    fn model_edits(&self, _: Program) -> bool {
        self.0 != "model_edits"
    }
    fn untainted(&self) -> bool {
        self.0 != "untainted"
    }
    fn deletions(&self, _: &[(String, bool)]) -> bool {
        self.0 != "deletions"
    }
}

// Every check of a kind of work stops it alone, and no other does.
#[test]
fn each_disk_check_alone_stops_what_it_guards() {
    const ALL: [&str; 10] = [
        "refs",
        "history",
        "cwd",
        "links",
        "walk",
        "git_config",
        "script_bodies",
        "model_edits",
        "untainted",
        "deletions",
    ];
    let read = |fails| {
        let class = judge("cat a", false, "").unwrap();
        class.unasked().unwrap().clear(&Fails(fails)).is_some()
    };
    let work = |fails| {
        let class = judge("npm run build", false, "").unwrap();
        class.unasked().unwrap().clear(&Fails(fails)).is_some()
    };
    let asked = |command: &str, typed: &str, fails| {
        let typed = [typed.to_owned()];
        let wanted = user_asked(command, "", &typed).unwrap();
        wanted.clear(&Fails(fails)).is_some()
    };
    let add = |fails| asked("npm install lodash", "npm install lodash", fails);
    let delete = |fails| asked("rm a.txt", "delete a.txt", fails);
    type Guard<'a> = (&'a dyn Fn(&'static str) -> bool, &'a [&'a str]);
    let guards: [Guard; 4] = [
        (&read, &["cwd", "links", "walk", "git_config"]),
        (&work, &["cwd", "script_bodies", "model_edits", "untainted"]),
        (&add, &["cwd", "script_bodies", "model_edits", "untainted"]),
        (&delete, &["cwd", "deletions", "untainted"]),
    ];
    for (kind, (goes, stops)) in guards.iter().enumerate() {
        assert!(goes("nothing"), "{kind}");
        for check in ALL {
            assert_eq!(goes(check), !stops.contains(&check), "{kind} {check}");
        }
    }
}

// A quoted line or a question anywhere in the message takes nothing as asked.
#[test]
fn a_quoted_line_or_a_question_asks_for_nothing() {
    for typed in [
        "add lodash with npm\n>",
        ">\nadd lodash with npm",
        "add lodash with npm? thanks.",
        "add lodash? thanks.",
    ] {
        let typed = [typed.to_owned()];
        assert!(
            user_asked("npm install lodash", "", &typed).is_none(),
            "{typed:?}"
        );
    }
    // A question beside a whole sentence that does name the file.
    for typed in [
        "delete a.txt. delete b.txt?",
        "delete a.txt. delete b.txt >",
    ] {
        assert!(
            user_asked("rm a.txt", "", &[typed.to_owned()]).is_none(),
            "{typed}"
        );
    }
}

// What fetches taints the turn: network programs, git's network verbs, a host
// of GitHub and a program named by its path.
#[test]
fn what_may_bring_text_from_outside_is_marked_as_network() {
    for command in ["curl example.com", "npx x", "git pull", "./tool"] {
        let class = judge(command, false, "").unwrap();
        assert!(class.effects.network, "{command}");
    }
    for command in ["cargo test", "git status", "touch x"] {
        let class = judge(command, false, "").unwrap();
        assert!(!class.effects.network, "{command}");
    }
}

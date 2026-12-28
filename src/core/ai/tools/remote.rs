//! Whether the program of a pane is a session on another machine, and which.
//! Pure. Only the host and the user are ever taken from the arguments: the
//! rest can hold keys, options or commands.

use std::fmt;

use crate::core::ai::sanitize::redact_tokens;

/// Another machine, as far as its host and user can be read safely.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Remote {
    pub host: Option<String>,
    pub user: Option<String>,
}

/// The `user@host` of it, or `another machine`.
impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.user, &self.host) {
            (Some(user), Some(host)) => write!(f, "{user}@{host}"),
            (None, Some(host)) => f.write_str(host),
            _ => f.write_str("another machine"),
        }
    }
}

impl Remote {
    /// Where it is, as words after "on": `ana@devbox, not this machine`, or
    /// `another machine`.
    pub fn place(&self) -> String {
        match self.host {
            Some(_) => format!("{self}, not this machine"),
            None => self.to_string(),
        }
    }
}

/// The name of the program of a remote session, for a line that shows nothing
/// else of its arguments.
pub fn program(argv: &[String]) -> &str {
    let first = argv.first().map_or("", |first| name(first));
    match first {
        "ssh" | "autossh" => first,
        _ => "mosh",
    }
}

/// The longest host and user taken, in characters.
const HOST_CAP: usize = 80;
const USER_CAP: usize = 32;
/// The flags of ssh that take no value, and those that take one.
const SSH_ALONE: &str = "46AaCfGgKkMNnqsTtVvXxYy";
const SSH_VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// The other machine `argv` is a session on: `ssh`, `mosh` or `autossh`.
/// `None` when it is none of them, or one that connects nowhere. `Some` with
/// no host when the host cannot be read safely.
pub fn remote_of(argv: &[String]) -> Option<Remote> {
    let (first, args) = argv.split_first()?;
    match name(first) {
        "ssh" => ssh(args),
        "autossh" => autossh(args),
        "mosh" => mosh(args),
        "mosh-client" => mosh_client(args),
        // `mosh` is a perl script until it becomes `mosh-client`.
        "perl" => {
            let (script, args) = args.split_first()?;
            (name(script) == "mosh").then(|| mosh(args)).flatten()
        }
        _ => None,
    }
}

fn name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Options are read as ssh reads them: also after the destination, until the
/// first word of a command, and the first value of a setting wins.
fn ssh(args: &[String]) -> Option<Remote> {
    let (mut destination, mut user, mut host_name) = (None, None, None);
    let mut words = args.iter();
    let mut options = true;
    while let Some(word) = words.next() {
        let flags = word
            .strip_prefix('-')
            .filter(|flags| options && !flags.is_empty());
        if options && word == "--" {
            options = false;
        } else if let Some(flags) = flags {
            for (at, flag) in flags.char_indices() {
                // It prints, controls or forwards: nothing typed in the
                // pane runs on the other machine.
                if options && "GNO".contains(flag) {
                    return None;
                }
                if SSH_ALONE.contains(flag) {
                    continue;
                }
                // What it cannot place may be the value of an unknown flag.
                if !SSH_VALUED.contains(flag) {
                    return Some(Remote::default());
                }
                let attached = &flags[at + flag.len_utf8()..];
                let value = match attached {
                    "" => words.next().map(String::as_str),
                    attached => Some(attached),
                };
                let Some(value) = value else {
                    return Some(Remote::default());
                };
                match flag {
                    'l' => _ = user.get_or_insert(value),
                    'o' => {
                        let Some((key, value)) = option_line(value) else {
                            break;
                        };
                        // ssh takes quotes off a keyword: which setting it
                        // is then stays unsure.
                        if key.contains('"') {
                            return Some(Remote::default());
                        }
                        if key.eq_ignore_ascii_case("user") {
                            user.get_or_insert(value);
                        } else if key.eq_ignore_ascii_case("hostname") {
                            host_name.get_or_insert(value);
                        }
                    }
                    _ => {}
                }
                break;
            }
        } else if destination.is_none() {
            let (at_user, host) = split_destination(word);
            // `user@` sets the user unless `-l` came first.
            if let Some(at_user) = at_user {
                user.get_or_insert(at_user);
            }
            destination = Some(host);
        } else {
            break;
        }
    }
    let destination = destination?;
    let host = match host_name {
        // ssh fills a `%h` or `%n` itself: the text is not the host.
        Some(name) => (!name.contains('%')).then_some(name),
        None => Some(destination),
    };
    Some(Remote {
        host: host.and_then(safe_host),
        user: user.and_then(safe_user),
    })
}

/// The key and value of an `-o` line, split as ssh splits it: at blanks or
/// one `=`, with blanks around either, and the value bare or in quotes.
fn option_line(line: &str) -> Option<(&str, &str)> {
    let blank = |c: char| c.is_ascii_whitespace();
    let line = line.trim_matches(blank);
    let at = line.find(|c| c == '=' || blank(c))?;
    let (key, rest) = line.split_at(at);
    let rest = rest.trim_start_matches(blank);
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let value = rest.trim_start_matches(blank);
    let bare = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
    Some((key, bare.unwrap_or(value)))
}

/// The user and host of `[user@]host` or `ssh://[user@]host[:port]`. A user
/// with a password in it is left out by [`safe_user`].
fn split_destination(word: &str) -> (Option<&str>, &str) {
    let (rest, uri) = match word.strip_prefix("ssh://") {
        Some(rest) => (rest.split('/').next().unwrap_or(rest), true),
        None => (word, false),
    };
    let (user, host) = match rest.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, rest),
    };
    let bracketed = host
        .strip_prefix('[')
        .and_then(|host| host.split_once(']'))
        .map(|(host, _)| host);
    let host = match bracketed {
        Some(host) => host,
        None if uri => host.split(':').next().unwrap_or(host),
        None => host,
    };
    (user, host)
}

fn autossh(args: &[String]) -> Option<Remote> {
    let mut rest = args;
    while let Some((word, tail)) = rest.split_first() {
        match word.as_str() {
            "-f" | "-V" => rest = tail,
            "-M" => rest = tail.get(1..).unwrap_or_default(),
            word if word.starts_with("-M") => rest = tail,
            _ => break,
        }
    }
    ssh(rest)
}

/// Only the options of mosh that are known, so none is taken for the host.
fn mosh(args: &[String]) -> Option<Remote> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "-p" => _ = words.next(),
            "-4" | "-6" | "-a" | "-n" => {}
            "--" => return words.next().map(|word| plain(word)),
            word if word.starts_with("--") && word.contains('=') => {}
            "--local" | "--no-init" | "--no-ssh-pty" => {}
            "--predict-overwrite" | "--no-predict" => {}
            "--version" | "--help" => return None,
            word if word.starts_with('-') => return Some(Remote::default()),
            word => return Some(plain(word)),
        }
    }
    None
}

/// `[user@]host`, as mosh takes it.
fn plain(word: &str) -> Remote {
    let (user, host) = split_destination(word);
    Remote {
        host: safe_host(host),
        user: user.and_then(safe_user),
    }
}

/// `mosh` starts it as `mosh-client -# <its own arguments> | <ip> <port>`,
/// with the arguments in one word or several. Without them only an address is
/// left, which is not what the user named.
fn mosh_client(args: &[String]) -> Option<Remote> {
    let line = args.join(" ");
    let said = line.strip_prefix("-# ").and_then(|rest| {
        let (own, _) = rest.split_once('|')?;
        let words: Vec<String> = own.split_whitespace().map(str::to_owned).collect();
        mosh(&words)
    });
    Some(said.unwrap_or_default())
}

/// `text` when it is made only of what a host name or an address is made of,
/// and does not look like a secret.
fn safe_host(text: &str) -> Option<String> {
    safe(text, HOST_CAP, ".-_:%")
}

fn safe_user(text: &str) -> Option<String> {
    safe(text, USER_CAP, ".-_$")
}

fn safe(text: &str, cap: usize, marks: &str) -> Option<String> {
    let plain = !text.is_empty()
        && text.len() <= cap
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || marks.contains(c))
        && redact_tokens(text) == text;
    plain.then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(words: &str) -> Option<String> {
        let argv: Vec<String> = words.split(' ').map(str::to_owned).collect();
        remote_of(&argv).map(|remote| remote.to_string())
    }

    #[test]
    fn ssh_names_the_host_and_the_user_and_nothing_else() {
        for (words, want) in [
            ("ssh devbox", "devbox"),
            ("/usr/bin/ssh ana@devbox", "ana@devbox"),
            ("ssh -l ana devbox", "ana@devbox"),
            ("ssh -lana devbox", "ana@devbox"),
            ("ssh -l root ana@devbox", "root@devbox"),
            ("ssh ana@devbox -l root", "ana@devbox"),
            ("ssh -tt -p 2222 -i /home/a/.ssh/key devbox", "devbox"),
            ("ssh -4Ap2222 -o StrictHostKeyChecking=no devbox", "devbox"),
            ("ssh devbox -p 22 cat /etc/hosts", "devbox"),
            ("ssh devbox echo -l root", "devbox"),
            ("ssh -- devbox", "devbox"),
            ("ssh -o User=ana devbox", "ana@devbox"),
            ("ssh -oHostName=10.0.0.7 alias", "10.0.0.7"),
            ("ssh ssh://ana@devbox:2222", "ana@devbox"),
            ("ssh ana@[2001:db8::1]", "ana@2001:db8::1"),
            ("ssh ssh://[2001:db8::1]:22/", "2001:db8::1"),
            ("ssh fe80::1%eth0", "fe80::1%eth0"),
        ] {
            assert_eq!(told(words).as_deref(), Some(want), "{words}");
        }
    }

    #[test]
    fn mosh_and_a_simple_autossh_are_read_too() {
        for (words, want) in [
            ("mosh ana@devbox", "ana@devbox"),
            ("mosh --ssh=ssh -p 60001 devbox -- tmux", "devbox"),
            ("perl /usr/bin/mosh devbox", "devbox"),
            (
                "/usr/bin/mosh-client -# ana@devbox | 10.0.0.7 60001",
                "ana@devbox",
            ),
            ("autossh -M 0 ana@devbox", "ana@devbox"),
            ("autossh -M0 -f -p 2222 devbox", "devbox"),
        ] {
            assert_eq!(told(words).as_deref(), Some(want), "{words}");
        }
    }

    #[test]
    fn what_cannot_be_read_safely_is_another_machine() {
        for words in [
            "ssh -Z devbox",
            "ssh $(id)",
            "ssh bad\u{1b}[2Jhost",
            "ssh host\u{202e}evil",
            "ssh -p",
            concat!("ssh AKIA", "AAAAAAAAAAAAAAAA"),
            "mosh --unknown value devbox",
            "mosh-client 10.0.0.7 60001",
            "autossh -Z devbox",
        ] {
            assert_eq!(told(words).as_deref(), Some("another machine"), "{words}");
        }
        let long = format!("ssh {}", "a".repeat(300));
        assert_eq!(told(&long).as_deref(), Some("another machine"));
        // A password in a URI is never shown: the user is left out.
        assert_eq!(
            told(concat!("ssh ssh://ana", ":", "aaaa", "@devbox")).as_deref(),
            Some("devbox")
        );
    }

    // ssh fills `%h` and the like itself: what is written is not the host.
    #[test]
    fn a_host_name_with_a_token_is_another_machine() {
        for words in [
            "ssh -o HostName=%h.internal db",
            "ssh -oHostName=%h db",
            "ssh -o HostName=10.0.0.%n db",
        ] {
            assert_eq!(told(words).as_deref(), Some("another machine"), "{words}");
        }
        let argv = ["ssh", "-o", "HostName %h", "db"].map(str::to_owned);
        assert_eq!(remote_of(&argv), Some(Remote::default()));
    }

    // As ssh splits an `-o` line: any blank or one `=`, with blanks around.
    #[test]
    fn an_option_line_is_split_as_ssh_splits_it() {
        for option in [
            "HostName\t10.0.0.7",
            " HostName=10.0.0.7",
            "\thostname = 10.0.0.7 ",
            "HostName = \"10.0.0.7\"",
        ] {
            for argv in [
                vec!["ssh".to_owned(), "-o".into(), option.into(), "alias".into()],
                vec!["ssh".to_owned(), format!("-o{option}"), "alias".into()],
            ] {
                let told = remote_of(&argv).map(|remote| remote.to_string());
                assert_eq!(told.as_deref(), Some("10.0.0.7"), "{argv:?}");
            }
        }
        let argv = ["ssh", "-o", " User\tana", "box"].map(str::to_owned);
        assert_eq!(remote_of(&argv).unwrap().to_string(), "ana@box");
    }

    // ssh takes quotes off a keyword: what names the host is then unsure.
    #[test]
    fn a_quoted_keyword_is_another_machine() {
        for option in [
            "\"HostName\" 10.0.0.7",
            "Host\"Name\" 10.0.0.7",
            "\"User\"=ana",
        ] {
            let argv = ["ssh", "-o", option, "alias"].map(str::to_owned);
            assert_eq!(remote_of(&argv), Some(Remote::default()), "{option}");
        }
    }

    #[test]
    fn the_first_host_name_wins() {
        assert_eq!(
            told("ssh -o HostName=10.0.0.7 -o HostName=10.0.0.8 alias").as_deref(),
            Some("10.0.0.7")
        );
    }

    // They print, control or forward: nothing typed there runs elsewhere.
    #[test]
    fn ssh_without_a_session_is_not_remote() {
        for words in [
            "ssh -G devbox",
            "ssh -O check devbox",
            "ssh -Oexit devbox",
            "ssh -N -L 8080:localhost:80 devbox",
            "ssh -fNL 8080:localhost:80 devbox",
            "ssh devbox -N",
            "autossh -M 0 -N devbox",
        ] {
            assert_eq!(told(words), None, "{words}");
        }
    }

    #[test]
    fn a_program_that_connects_nowhere_is_not_remote() {
        for words in [
            "zsh",
            "ssh",
            "ssh -V",
            "ssh -Q cipher",
            "mosh --version",
            "git push",
            "vim ssh devbox",
            "perl script.pl devbox",
            "ssh-add -l",
            "sshd",
        ] {
            assert_eq!(told(words), None, "{words}");
        }
    }
}

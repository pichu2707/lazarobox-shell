//! Turns the JSON of `gh` into the text a model reads. Every field is
//! attacker text: it is cleaned, stripped of HTML comments, flattened when it
//! is one line, redacted, then capped, in that order, so a cut can never split
//! a secret and a title cannot fake a header. We write every label ourselves;
//! the JSON only supplies values. Pure.

use std::fmt::Write;

use serde_json::Value;

use super::{GhCall, PROJECT_LIST_MAX, Repo, Slug, slug_of};
use crate::core::ai::{
    memory::redact::{MASK, spans},
    sanitize::{clean, is_filler},
    tools::label::{self, CAP_MARKER, OUTPUT_CAP},
};

const BODY_CAP: usize = 12 * 1024;
const COMMENT_CAP: usize = 3 * 1024;
const LINE_CAP: usize = 256;
const MAX_COMMENTS: usize = 30;
const MAX_FILES: usize = 100;
/// The most custom fields shown of a project item, and values of a list.
const MAX_FIELDS: usize = 12;
const MAX_VALUES: usize = 10;

/// `gh` answered with JSON this build cannot read. It carries nothing: a
/// parse error can quote the text it choked on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Unreadable;

/// A finished result: the wrapped text for the model and a row summary made
/// of counts only, never of attacker text.
#[derive(PartialEq, Eq, Debug)]
pub struct Output {
    pub text: String,
    pub summary: String,
}

/// Reads a field the call did not promise: a missing or mistyped one is
/// empty, never an error, so an unknown `gh` shape still renders.
fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn num(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or_default()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

/// The JSON of `gh`, an object or an array as the call expects.
fn parse(json: &str, array: bool) -> Result<Value, Unreadable> {
    let value: Value = serde_json::from_str(json).map_err(|_| Unreadable)?;
    if value.is_array() == array && (array || value.is_object()) {
        Ok(value)
    } else {
        Err(Unreadable)
    }
}

/// Collects whether any cap cut something.
#[derive(Default)]
struct Text {
    cut: bool,
}

impl Text {
    /// A multi-line field of at most `cap` bytes. Every line is prefixed, so
    /// no line of attacker text can start at column 0, where our own
    /// structure lines live.
    fn field(&mut self, raw: &str, cap: usize) -> String {
        let text = self.capped(body(&strip_comments(&scrub(raw))), cap);
        text.split('\n')
            .map(|l| {
                if l.is_empty() {
                    "|".to_owned()
                } else {
                    format!("| {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A one-line field: no newline survives, and a secret with a line break
    /// in it is hidden whole.
    fn line(&mut self, raw: &str) -> String {
        self.capped(flat(&strip_comments(&scrub(raw))), LINE_CAP)
    }

    fn capped(&mut self, mut text: String, cap: usize) -> String {
        if text.len() > cap {
            let end = (0..=cap)
                .rev()
                .find(|&i| text.is_char_boundary(i))
                .unwrap_or(0);
            text.truncate(end);
            text.push_str(" [cut]");
            self.cut = true;
        }
        text
    }

    /// The label names of an issue or pull request, comma separated.
    fn labels(&mut self, item: &Value) -> String {
        let names: Vec<String> = list(item, "labels")
            .iter()
            .map(|l| self.line(&text(l, "name")))
            .collect();
        names.join(", ")
    }

    /// The `login` of an author object.
    fn who(&mut self, item: &Value) -> String {
        self.line(&text(&item["author"], "login"))
    }
}

/// `text` on one line, its words one space apart, with its secrets masked, the
/// ones broken by a line break too.
fn flat(text: &str) -> String {
    let breaks = |c: char| c.is_whitespace() && c != ' ' && c != '\t';
    let (mut out, mut lines) = (String::new(), Vec::new());
    for line in text.split(breaks) {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        out += if out.is_empty() { "" } else { " " };
        lines.push((out.len(), out.len() + line.len()));
        out += &line;
    }
    masked(&out, &lines, |_, _, _| true)
}

/// A text of several lines with its secrets masked. One broken by a line break
/// is masked with the lines that look like the rest of it: ordinary text after
/// a secret stays.
fn body(text: &str) -> String {
    let mut lines = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let start = at + (line.len() - line.trim_start().len());
        if !line.trim().is_empty() {
            lines.push((start, start + line.trim().len()));
        }
        at += line.len() + 1;
    }
    masked(text, &lines, goes_on)
}

/// Whether `word`, the first of a line and `whole` when it is all of it, looks
/// like the rest of a secret that `before` starts, and not like prose or the
/// name of a file or a variable.
fn goes_on(before: &str, word: &str, whole: bool) -> bool {
    let token = |b: u8| b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b);
    let any = |of: fn(&u8) -> bool| word.as_bytes().iter().any(of);
    let mixed = any(u8::is_ascii_digit) && any(u8::is_ascii_alphabetic);
    let capitals = word.bytes().skip(1).any(|b| b.is_ascii_uppercase());
    word.bytes().all(token) && (mixed || (whole && capitals && !before.ends_with(':')))
}

/// Most lines one secret is followed over.
const BROKEN_MAX: usize = 64;

/// `text` with its secrets masked, and with the ones that show only when a line
/// is read on into the first word of the next, with no break between them.
/// `lines` are its lines without the blanks around them, blank ones left out;
/// `joins` says whether a word goes on from the text before it.
fn masked(text: &str, lines: &[(usize, usize)], joins: fn(&str, &str, bool) -> bool) -> String {
    let mut found = spans(text);
    for (k, &(start, end)) in lines.iter().enumerate() {
        // The pieces read as one, each with where it comes from.
        let mut glued = text[start..end].to_owned();
        let mut pieces = vec![(0, start)];
        for &(from, to) in lines[k + 1..].iter().take(BROKEN_MAX) {
            let line = &text[from..to];
            let word = line.split([' ', '\t']).next().unwrap_or(line);
            let whole = word.len() == line.len();
            if !joins(&glued, word, whole) {
                break;
            }
            pieces.push((glued.len(), from));
            glued.push_str(word);
            if !whole {
                break;
            }
        }
        if pieces.len() == 1 {
            continue;
        }
        let first = end - start;
        for (a, b) in spans(&glued) {
            if a <= first && b > first {
                let of = |at: usize| pieces.partition_point(|&(piece, _)| piece <= at) - 1;
                let (from, to) = (pieces[of(a)], pieces[of(b - 1)]);
                found.push((from.1 + a - from.0, to.1 + b - to.0));
            }
        }
    }
    found.sort_unstable();
    let (mut out, mut copied, mut last) = (String::new(), 0, None);
    for (a, b) in found {
        if last.is_none_or(|end| a >= end) {
            out += &text[copied..a];
            out += MASK;
        }
        copied = b.max(copied);
        last = Some(copied);
    }
    out + &text[copied..]
}

/// The repository an item of a project is of, in lowercase: none for a draft
/// and for an item the token cannot see, empty for one that has no valid name.
fn home(item: &Value) -> Option<String> {
    let content = &item["content"];
    let name = content["repository"].as_str().unwrap_or_default();
    let placed = matches!(content["type"].as_str(), Some("Issue" | "PullRequest"));
    let valid = |name: &str| Repo::new(name).map(|_| name.to_ascii_lowercase());
    (placed || !name.is_empty()).then(|| valid(name).unwrap_or_default())
}

/// The repository a field of an item links to, when all of `text` is a link:
/// empty when it has no valid name.
fn linked(text: &str) -> Option<String> {
    const SITE: &str = "https://github.com/";
    let site = text.get(..SITE.len())?;
    let path = &text[SITE.len()..];
    let mut parts = path.splitn(3, '/');
    let (owner, name) = (parts.next()?, parts.next()?);
    // The pages of an owner are of no repository.
    let pages = ["orgs", "users"].contains(&owner);
    let name = format!("{owner}/{name}");
    (site.eq_ignore_ascii_case(SITE) && !pages)
        .then(|| Repo::new(&name).map_or(String::new(), |_| name.to_ascii_lowercase()))
}

/// The fields of an item that can hold links: its own ones.
fn is_field(name: &str) -> bool {
    !["id", "title", "status", "content", "repository"].contains(&name)
}

/// The repositories the links of an item go to.
fn links(item: &Value) -> impl Iterator<Item = String> {
    let fields = item.as_object().into_iter().flatten();
    fields
        .filter(|(name, _)| is_field(name))
        .flat_map(|(_, v)| v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice))
        .filter_map(|v| linked(v.as_str()?))
}

/// The repositories other than `origin` that the items of a project reply are
/// of or link to, each once, in their order; empty for one with no valid name.
pub fn other_repos(json: &str, origin: &Slug) -> Vec<String> {
    let all = parse(json, false).unwrap_or_default();
    let origin = origin.to_string().to_ascii_lowercase();
    let mut names = Vec::new();
    for name in list(&all, "items")
        .iter()
        .flat_map(|i| home(i).into_iter().chain(links(i)))
    {
        if name != origin && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// What [`keep_repos`] took out of a reply.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Left {
    pub items: usize,
    pub links: usize,
}

/// The reply without the items of other repositories than `origin` and the
/// `allowed` ones, without the links to them in the items that stay, and how
/// many those are.
pub fn keep_repos(json: &str, origin: &Slug, allowed: &[String]) -> (String, Left) {
    let mut all = parse(json, false).unwrap_or_default();
    let origin = origin.to_string().to_ascii_lowercase();
    let ours = |name: String| name == origin || allowed.contains(&name);
    let mut left = Left::default();
    let Some(items) = all["items"].as_array_mut() else {
        return (json.to_owned(), left);
    };
    let before = items.len();
    items.retain(|item| home(item).is_none_or(ours));
    left.items = before - items.len();
    let mut stays = |v: &Value| {
        let stays = v.as_str().and_then(linked).is_none_or(ours);
        left.links += usize::from(!stays);
        stays
    };
    let fields = items.iter_mut().filter_map(Value::as_object_mut).flatten();
    for (_, field) in fields.filter(|(name, _)| is_field(name)) {
        match field {
            Value::Array(values) => values.retain(&mut stays),
            one if !stays(one) => *one = Value::Null,
            _ => {}
        }
    }
    (all.to_string(), left)
}

/// Room for the names in the question about the items of a project.
const NAMES_ROOM: usize = 160;

/// The first of `repos` for the question, whole names while they fit, and how
/// many those are.
pub fn named(repos: &[String]) -> (String, usize) {
    let mut out = String::new();
    for (n, repo) in repos.iter().enumerate() {
        if n > 0 && out.len() + repo.len() > NAMES_ROOM {
            return (out, n);
        }
        out += if n > 0 { ", " } else { "" };
        out += repo;
    }
    (out, repos.len())
}

/// The repository that answered instead of `asked`, when GitHub followed a
/// renamed or transferred one: what the links of the reply say. An answer that
/// does not say is unreadable.
pub fn moved(json: &str, asked: &Slug) -> Result<Option<Slug>, Unreadable> {
    let all: Value = serde_json::from_str(json).map_err(|_| Unreadable)?;
    let one = std::slice::from_ref(&all);
    for item in all.as_array().map_or(one, Vec::as_slice) {
        let url = item["url"].as_str().ok_or(Unreadable)?;
        let path = url.strip_prefix("https://github.com/").ok_or(Unreadable)?;
        let name: Vec<&str> = path.splitn(3, '/').take(2).collect();
        let slug = slug_of(&format!("https://github.com/{}", name.join("/"))).ok_or(Unreadable)?;
        if !(slug.to_string()).eq_ignore_ascii_case(&asked.to_string()) {
            return Ok(Some(slug));
        }
    }
    Ok(None)
}

/// The shared sanitizer, then the characters it keeps but that show nothing
/// (the [`is_filler`] set: variation selectors, fillers, the braille blank...).
/// Only GitHub text loses them: the shared sanitizer keeps
/// U+FE0F so emoji elsewhere stay whole.
fn scrub(raw: &str) -> String {
    clean(raw).chars().filter(|&c| !is_filler(c)).collect()
}

/// Drops `<!-- ... -->`, an unterminated one to the end. A removed comment
/// leaves nothing and the text around it is read again, so halves of a secret
/// or of an opener join and are caught. One pass, linear: after each
/// character the tail of the output is checked for an opener.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(c) = text[pos..].chars().next() {
        pos += c.len_utf8();
        out.push(c);
        if out.ends_with("<!--") {
            out.truncate(out.len() - 4);
            match text[pos..].find("-->") {
                Some(end) => pos += end + 3,
                None => break,
            }
        }
    }
    out
}

/// Renders `json` for `call` on `slug`, with `note` (ours, possibly empty) as
/// the first line, and wraps it as untrusted data under `nonce`.
pub fn render(
    nonce: &str,
    call: &GhCall,
    slug: &Slug,
    note: &str,
    json: &str,
) -> Result<Output, Unreadable> {
    let mut t = Text::default();
    let mut out = String::new();
    if !note.is_empty() {
        writeln!(out, "note: {}", t.line(note)).ok();
    }
    let summary = match *call {
        GhCall::IssueList { state, limit, .. } => {
            let all = parse(json, true)?;
            let all = all.as_array().map_or(&[][..], Vec::as_slice);
            let shown = all.len().min(usize::from(limit));
            writeln!(
                out,
                "GitHub issues of {slug} ({}), {shown} shown:",
                state.word()
            )
            .ok();
            for item in &all[..shown] {
                let labels = t.labels(item);
                let labels = if labels.is_empty() {
                    labels
                } else {
                    format!(" ({labels})")
                };
                let (title, state) = (t.line(&text(item, "title")), t.line(&text(item, "state")));
                writeln!(
                    out,
                    "#{} [{}] {title}{labels}",
                    num(item, "number"),
                    state.to_lowercase()
                )
                .ok();
            }
            let more = all.len() > shown;
            if more {
                writeln!(out, "[more issues exist beyond the limit of {limit}]").ok();
            }
            format!("{shown} issues{}", if more { ", more exist" } else { "" })
        }
        GhCall::IssueView {
            number,
            comments: asked,
            ..
        } => {
            let item = parse(json, false)?;
            writeln!(out, "GitHub issue #{number} of {slug}").ok();
            head(&mut out, &mut t, &item);
            writeln!(out, "body:\n{}", t.field(&text(&item, "body"), BODY_CAP)).ok();
            let all = if asked { list(&item, "comments") } else { &[] };
            comments(&mut out, &mut t, all, asked);
            if all.is_empty() {
                format!("issue #{number}")
            } else {
                format!("issue #{number}, {} comments", all.len())
            }
        }
        GhCall::ProjectList { owner } => {
            let all = parse(json, false)?;
            if !all["projects"].is_array() {
                return Err(Unreadable);
            }
            let all = list(&all, "projects");
            let shown = all.len().min(PROJECT_LIST_MAX);
            let who = owner.map_or_else(
                || slug.owner().map(|o| o.to_string()).unwrap_or_default(),
                |o| o.to_string(),
            );
            writeln!(out, "GitHub projects of {who}, {shown} shown:").ok();
            for item in &all[..shown] {
                let state = if item["closed"].as_bool().unwrap_or(false) {
                    "closed"
                } else {
                    "open"
                };
                let (title, about) = (
                    t.line(&text(item, "title")),
                    t.line(&text(item, "shortDescription")),
                );
                let about = if about.is_empty() {
                    about
                } else {
                    format!(": {about}")
                };
                writeln!(out, "#{} [{state}] {title}{about}", num(item, "number")).ok();
            }
            let more = all.len() > shown;
            if more {
                writeln!(
                    out,
                    "[more projects exist beyond the limit of {PROJECT_LIST_MAX}]"
                )
                .ok();
            }
            format!("{shown} projects{}", if more { ", more exist" } else { "" })
        }
        GhCall::ProjectItems { number, .. } => {
            let all = parse(json, false)?;
            if !all["items"].is_array() {
                return Err(Unreadable);
            }
            let who = call.project_owner(slug).map(|o| o.to_string());
            let who = who.unwrap_or_default();
            items(&mut out, &mut t, &all, &format!("#{number} of {who}"))
        }
        GhCall::PrView { number } => {
            let item = parse(json, false)?;
            writeln!(out, "GitHub pull request #{number} of {slug}").ok();
            head(&mut out, &mut t, &item);
            let draft = if item["isDraft"].as_bool().unwrap_or(false) {
                "draft"
            } else {
                "ready"
            };
            let (head_ref, base_ref) = (
                t.line(&text(&item, "headRefName")),
                t.line(&text(&item, "baseRefName")),
            );
            writeln!(out, "branches: {head_ref} -> {base_ref} ({draft})").ok();
            let changed = num(&item, "changedFiles");
            writeln!(
                out,
                "changes: +{} -{} in {changed} files",
                num(&item, "additions"),
                num(&item, "deletions")
            )
            .ok();
            writeln!(
                out,
                "description:\n{}",
                t.field(&text(&item, "body"), BODY_CAP)
            )
            .ok();
            writeln!(out, "files:").ok();
            let files = list(&item, "files");
            for file in files.iter().take(MAX_FILES) {
                writeln!(
                    out,
                    "  {} +{} -{}",
                    t.line(&text(file, "path")),
                    num(file, "additions"),
                    num(file, "deletions")
                )
                .ok();
            }
            let listed = files.len().min(MAX_FILES) as u64;
            t.cut |= files.len() > MAX_FILES;
            if changed > listed {
                writeln!(out, "[{} more files are not listed]", changed - listed).ok();
            }
            writeln!(out, "checks:").ok();
            let checks = list(&item, "statusCheckRollup");
            for check in checks {
                let name = [text(check, "name"), text(check, "context")]
                    .into_iter()
                    .find(|n| !n.is_empty());
                let result = ["conclusion", "state", "status"]
                    .into_iter()
                    .map(|k| text(check, k))
                    .find(|r| !r.is_empty());
                let (name, result) = (
                    t.line(&name.unwrap_or_default()),
                    t.line(&result.unwrap_or_else(|| "unknown".into())),
                );
                writeln!(out, "  {name}: {}", result.to_lowercase()).ok();
            }
            format!("pr #{number}, {changed} files, {} checks", checks.len())
        }
    };
    // Keep room for the one marker, so the wrapper never cuts again.
    let room = OUTPUT_CAP - CAP_MARKER.len() - 1;
    if out.len() > room {
        let end = (0..=room)
            .rev()
            .find(|&i| out.is_char_boundary(i))
            .unwrap_or(0);
        out.truncate(end);
        out.push('\n');
        t.cut = true;
    }
    let cut = t.cut;
    if cut {
        out.push_str(CAP_MARKER);
    }
    Ok(Output {
        text: label::wrap(nonce, &out),
        summary: if cut {
            format!("{summary}, output cut")
        } else {
            summary
        },
    })
}

/// Title, state, author and labels of an issue or a pull request.
fn head(out: &mut String, t: &mut Text, item: &Value) {
    let (title, state, author, labels) = (
        t.line(&text(item, "title")),
        t.line(&text(item, "state")),
        t.who(item),
        t.labels(item),
    );
    writeln!(
        out,
        "title: {title}\nstate: {}\nauthor: {author}\nlabels: {labels}",
        state.to_lowercase()
    )
    .ok();
}

/// Room kept for the lines around the items of a project.
const ITEM_HEADS: usize = 200;

/// The items of the project `name`, whole ones only while they fit, and how
/// many more it has. Returns the summary.
fn items(out: &mut String, t: &mut Text, all: &Value, name: &str) -> String {
    let budget = OUTPUT_CAP
        .saturating_sub(CAP_MARKER.len() + 1 + ITEM_HEADS)
        .saturating_sub(out.len());
    let read = list(all, "items");
    let (mut blocks, mut shown) = (String::new(), 0);
    for item in read {
        let block = item_block(t, item);
        if blocks.len() + block.len() > budget {
            t.cut = true;
            break;
        }
        blocks.push_str(&block);
        shown += 1;
    }
    let total = num(all, "totalCount").max(read.len() as u64);
    let more = total - shown;
    writeln!(
        out,
        "GitHub project {name}, {shown} of {total} items shown:"
    )
    .ok();
    out.push_str(&blocks);
    if more > 0 {
        writeln!(out, "[{more} more items are not shown]").ok();
        return format!("{shown} items, {more} more");
    }
    format!("{shown} items")
}

/// One item: a line of ours that starts with `- `, then one indented line per
/// field, so no text of the item can look like another item.
fn item_block(t: &mut Text, item: &Value) -> String {
    let content = &item["content"];
    let or = |text: String, other: &str| match text.is_empty() {
        true => other.to_owned(),
        false => text,
    };
    let kind = match content["type"].as_str() {
        Some("Issue") => "issue",
        Some("PullRequest") => "pull request",
        Some("DraftIssue") => "draft",
        _ => "item",
    };
    let place = match num(content, "number") {
        0 => String::new(),
        n => format!(" {}#{n}", t.line(&text(content, "repository"))),
    };
    let status = or(t.line(&text(item, "status")), "no status");
    let title = or(t.line(&text(item, "title")), "[no title]");
    let mut out = format!("- [{status}] {kind}{place}: {title}\n");
    // Nothing else reads the text of a draft.
    if kind == "draft" && !text(content, "body").trim().is_empty() {
        writeln!(
            out,
            "  {}",
            t.line(&format!("text: {}", text(content, "body")))
        )
        .ok();
    }
    let fields: Vec<(&String, String)> = item
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| is_field(name))
        .map(|(name, v)| (name, value(v)))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    // Name and value are cleaned as one line: a secret can need both.
    for (name, v) in fields.iter().take(MAX_FIELDS) {
        writeln!(out, "  {}", t.line(&format!("{name}: {v}"))).ok();
    }
    if fields.len() > MAX_FIELDS {
        writeln!(out, "  [{} more fields]", fields.len() - MAX_FIELDS).ok();
    }
    out
}

/// A field of a project as raw text: a list by its first values, an iteration
/// or a milestone by its title.
fn value(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(_) | Value::Number(_) => v.to_string(),
        Value::Array(all) => {
            let mut words: Vec<String> = all.iter().take(MAX_VALUES).map(value).collect();
            if all.len() > MAX_VALUES {
                words.push(format!("{} more", all.len() - MAX_VALUES));
            }
            words.join(", ")
        }
        Value::Object(_) => match (v["title"].as_str(), v["startDate"].as_str()) {
            (Some(title), Some(start)) => format!("{title} (from {start})"),
            (Some(title), None) => title.to_owned(),
            _ => "[not shown]".to_owned(),
        },
    }
}

/// Room kept for the two lines that head the comments.
const COMMENT_HEADS: usize = 160;

/// The newest comments that fit the space left in the output, at most
/// [`MAX_COMMENTS`], oldest first. The older ones are left out, and the lines
/// say how many were shown and how many were not. Without `asked` the JSON is
/// never read for comments and a line of ours says so.
fn comments(out: &mut String, t: &mut Text, all: &[Value], asked: bool) {
    if !asked {
        writeln!(out, "comments: not requested").ok();
        return;
    }
    let budget = OUTPUT_CAP
        .saturating_sub(CAP_MARKER.len() + 1 + COMMENT_HEADS)
        .saturating_sub(out.len());
    let mut blocks = Vec::new();
    let mut used = 0;
    for comment in all.iter().rev().take(MAX_COMMENTS) {
        let (who, body) = (t.who(comment), t.field(&text(comment, "body"), COMMENT_CAP));
        let block = format!("--- {who}\n{body}\n");
        if used + block.len() > budget {
            break;
        }
        used += block.len();
        blocks.push(block);
    }
    let left_out = all.len() - blocks.len();
    if left_out > 0 {
        writeln!(out, "[older comments omitted: {left_out} of {}]", all.len()).ok();
        t.cut = true;
    }
    writeln!(out, "comments ({}):", blocks.len()).ok();
    for block in blocks.iter().rev() {
        out.push_str(block);
    }
}

#[cfg(test)]
mod tests;

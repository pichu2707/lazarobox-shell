//! A `package.json` as bun may be trusted to read it (#1131). bun accepts
//! comments, trailing commas, a byte order mark and text after the object, and
//! keeps the first of two `scripts`, so the prompt can show what bun runs only
//! when the file is strict JSON with no repeated key. Pure.

use std::collections::HashSet;

use serde_json::{Map, Value};

/// Why a `package.json` is not one to trust.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    NotStrict,
    /// A key twice at the top level or inside `scripts`, however it is spelled.
    Repeated,
}

#[derive(Debug, Default)]
pub struct Manifest {
    /// The scripts that hold a command: any other value declares nothing.
    pub scripts: Map<String, Value>,
    /// It declares workspaces.
    pub workspaces: bool,
}

pub fn strict(bytes: &[u8]) -> Result<Manifest, Fault> {
    let mut json: Value = serde_json::from_slice(bytes).map_err(|_| Fault::NotStrict)?;
    if repeats_a_key(bytes) {
        return Err(Fault::Repeated);
    }
    let workspaces = json.get("workspaces").is_some();
    let mut scripts = match json.get_mut("scripts").map(Value::take) {
        Some(Value::Object(scripts)) => scripts,
        _ => Map::new(),
    };
    scripts.retain(|_, body| body.as_str().is_some_and(|body| !body.trim().is_empty()));
    Ok(Manifest {
        scripts,
        workspaces,
    })
}

/// Whether the top object, or its `scripts`, holds a key twice. `json` has
/// already parsed, so only its strings and brackets are followed: a string
/// before a `:` is a key, compared as it reads once unescaped.
fn repeats_a_key(json: &[u8]) -> bool {
    // One entry for each open object or list: the keys seen and the last one.
    let mut open: Vec<(HashSet<String>, String)> = Vec::new();
    let mut at = 0;
    while at < json.len() {
        match json[at] {
            b'{' | b'[' => open.push(Default::default()),
            b'}' | b']' => drop(open.pop()),
            b'"' => {
                let mut end = at + 1;
                while json.get(end).is_some_and(|byte| *byte != b'"') {
                    end += 1 + usize::from(json[end] == b'\\');
                }
                let string = json.get(at..=end).unwrap_or_default();
                let after = json.get(end + 1..).unwrap_or_default();
                let is_key = after.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b':');
                let judged = open.len() == 1 || (open.len() == 2 && open[0].1 == "scripts");
                if is_key && let Some((seen, last)) = open.last_mut() {
                    let Ok(key) = serde_json::from_slice::<String>(string) else {
                        return true;
                    };
                    if !seen.insert(key.clone()) && judged {
                        return true;
                    }
                    *last = key;
                }
                at = end;
            }
            _ => {}
        }
        at += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_key_of_the_top_object_or_of_scripts_may_not_repeat() {
        for fine in [
            r#"{"a": {"x": 1, "x": 2}, "b": ["scripts", "scripts"]}"#,
            r#"{"scripts": {"a": "{\"a\": 1", "b": "}"}, "a": 1}"#,
            r#"{"o": {"scripts": {"a": 1, "a": 2}}}"#,
            r#"["a", {"a": 1}]"#,
        ] {
            assert!(strict(fine.as_bytes()).is_ok(), "{fine}");
        }
        for twice in [
            r#"{"a": "}", "a" : 1}"#,
            r#"{"x": [{"y": 1}], "x": 2}"#,
            r#"{"scripts": {"a\tb": "1", "a\u0009b": "2"}}"#,
        ] {
            assert_eq!(
                strict(twice.as_bytes()).err(),
                Some(Fault::Repeated),
                "{twice}"
            );
        }
    }
}

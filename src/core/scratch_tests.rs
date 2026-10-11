use super::config::{Config, ConfigEdit};
use super::config_edit::apply_edit;
use std::borrow::Cow;

fn e(k: &'static str, v: &str) -> ConfigEdit { ConfigEdit{table:"ai",key:k,value:Cow::Owned(v.to_owned())} }

#[test]
fn roundtrip_hostile() {
    let hostile = [
        "llama3:8b-\"q4\"", "a\"b\\c", "a\nb", "a\r\nb", "\"\n[ai]\nengine = \"x", "é日本😀", "tab\there",
        "\u{7f}", "\u{1}", "'''", "\"\"\"", "\\", "\\u0041", " ", "x\n[statusline]\nposition = \"top\"\n#", "\u{2028}", "\u{feff}",
    ];
    for files in [
        None,
        Some("# mine\n[statusline]\nposition = \"bottom\" # c\n"),
        Some("[ai]\n# c1\nengine = \"o\" # t\n# c2\nmodel = \"a\"\n[tabbar]\nposition=\"top\"\n"),
        Some("[ai]\r\nengine = \"o\"\r\nmodel = \"a\"\r\n"),
        Some("ai = { engine = \"o\", model = \"p\" }\n"),
        Some("[ai]\nengine = 3\nmodel = true\n"),
    ] {
        for h in hostile {
            for (eng, model) in [("ollama", h), (h, "m"), (h, h)] {
                let out = apply_edit(files, &[e("engine", eng), e("model", model)]).unwrap();
                let p = Config::parse(&out).unwrap_or_else(|er| panic!("invalid toml {er}\n{out:?}"));
                assert_eq!(p.problems, Vec::<String>::new(), "{out:?}");
                assert_eq!(p.ai.engine.as_deref(), Some(eng).filter(|s| !s.is_empty()), "{out:?}");
                assert_eq!(p.ai.model.as_deref(), Some(model).filter(|s| !s.is_empty()), "{out:?}");
                // other tables untouched
                let raw: toml::Table = out.parse().unwrap();
                assert!(raw.keys().all(|k| ["ai","statusline","tabbar"].contains(&k.as_str())), "injected key {out:?}");
            }
        }
    }
}
#[test]
fn preserved() {
    let f = "# top\n[ai]\n# c1\nengine = \"o\" # t\n# c2\nmodel = \"a\"\n\n[x]\nk=1\n";
    let out = apply_edit(Some(f), &[e("engine","claude"), e("model","default")]).unwrap();
    assert_eq!(out, "# top\n[ai]\n# c1\nengine = \"claude\" # t\n# c2\nmodel = \"default\"\n\n[x]\nk=1\n");
    let out = apply_edit(Some("# mine\n[statusline]\nposition = \"bottom\"\n"), &[e("engine","ollama"), e("model","llama3:8b")]).unwrap();
    assert_eq!(out, "# mine\n[statusline]\nposition = \"bottom\"\n\n[ai]\nengine = \"ollama\"\nmodel = \"llama3:8b\"\n");
}
#[test]
fn ai_survives_other_problems() {
    let (_, ai, n) = Config::load_with_ai(Ok("[statusline]\nposition=\"mid\"\n[ai]\nengine=\"o\"\nmodel=\"m\"\n".into()));
    assert_eq!((ai.engine.as_deref(), ai.model.as_deref()), (Some("o"), Some("m"))); assert!(n.is_some());
    let (_, ai, n) = Config::load_with_ai(Ok("mouse=true\n[ai]\nengine=\"o\"\n".into()));
    assert_eq!(ai.engine.as_deref(), Some("o")); assert_eq!(n.as_deref(), Some("config: mouse is not supported yet"));
    let (_, ai, _) = Config::load_with_ai(Ok("ai.engine=\"o\"\n".into())); assert_eq!(ai.engine.as_deref(), Some("o"));
    let (_, ai, n) = Config::load_with_ai(Ok("ai = {engine=\"o\"}\n".into())); assert_eq!(ai.engine.as_deref(), Some("o")); assert_eq!(n, None);
    // unparseable -> default
    let (_, ai, n) = Config::load_with_ai(Ok("[ai\n".into())); assert_eq!(ai.engine, None); assert!(n.is_some());
}

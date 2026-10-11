use super::*;
use crate::core::ai::{CATALOG, EngineState, Status};
fn es(id: &'static str, st: Status, models: &[&str]) -> EngineState { EngineState{id, status:st, models: models.iter().map(|s|s.to_string()).collect(), version:None} }
fn det(f: &[EngineState]) -> Detection { Detection{engines: CATALOG.iter().map(|e| f.iter().find(|s|s.id==e.id).cloned().unwrap_or_else(|| es(e.id, Status::NotInstalled,&[]))).collect()} }
fn cfg(e: Option<&str>, m: Option<&str>) -> AiConfig { AiConfig{engine:e.map(String::from),model:m.map(String::from)} }
fn mk(e: Option<&str>, m: Option<&str>, d: Option<Detection>) -> MenuState { MenuState::open(&Config::default()).with_ai(cfg(e,m), d) }
fn key(m: &mut MenuState, c: KeyCode, kind: KeyEventKind, mods: KeyModifiers, rep: bool) -> MenuCommand { let mut k = KeyEvent::new(c, mods); k.kind = kind; m.on_key(&k, rep, &mut Config::default()) }
fn p(m: &mut MenuState, c: char) -> MenuCommand { key(m, KeyCode::Char(c), KeyEventKind::Press, KeyModifiers::NONE, false) }
fn sel(m: &MenuState) -> Vec<&'static str> { m.rows(&Config::default()).iter().filter_map(|r| match r { Row::Item{label,selected:true,..} => Some(*label), _=>None}).collect() }
fn vals(m: &MenuState) -> Vec<String> { m.rows(&Config::default()).iter().filter_map(|r| match r { Row::Item{value,..} => value.as_deref().map(String::from), _=>None}).collect() }

#[test] fn dup_models_stuck() {
    let d = det(&[es("ollama", Status::Available, &["a","a","b"])]);
    let mut m = mk(Some("ollama"), Some("a"), Some(d)); m.selected = Some(3);
    p(&mut m,'l'); p(&mut m,'l');
    assert_eq!(m.ai_draft().model.as_deref(), Some("b"), "duplicate model names trap cycling");
}
#[test] fn back_from_old() {
    let d = det(&[es("ollama", Status::Available, &["llama3:8b","qwen"])]);
    let mut m = mk(Some("ollama"), Some("old"), Some(d)); m.selected = Some(3);
    p(&mut m,'h'); assert_eq!(m.ai_draft().model.as_deref(), Some("qwen"));
    p(&mut m,'l'); assert_eq!(m.ai_draft().model.as_deref(), Some("old"));
    p(&mut m,'l'); assert_eq!(m.ai_draft().model.as_deref(), Some("llama3:8b"));
}
#[test] fn vanish_while_cycled_then_cycle() {
    let d = det(&[es("ollama", Status::Available, &["m"]), es("claude", Status::Available, &["default"])]);
    let mut m = mk(Some("ollama"), Some("m"), Some(d)); m.selected = Some(2);
    p(&mut m,'l'); assert_eq!(m.ai_draft().engine.as_deref(), Some("claude"));
    m.set_engines(Some(det(&[es("ollama", Status::Available, &["m"])])));
    assert_eq!(sel(&m), vec!["Engine"]);
    assert_eq!(vals(&m)[2], "claude (not detected)");
    p(&mut m,'l'); // claude is last choice -> wrap to none
    assert_eq!(m.ai_draft().engine, None);
    p(&mut m,'l'); assert_eq!(m.ai_draft().engine.as_deref(), Some("ollama"));
    p(&mut m,'l'); assert_eq!(m.ai_draft().engine.as_deref(), Some("claude")); // still offered as draft?
}
#[test] fn set_engines_on_each_ai_row_keeps_rowcount_and_selection() {
    for s in [2usize,3] {
      let mut m = mk(Some("ollama"), Some("m"), None); m.selected = Some(s);
      let n = m.rows(&Config::default()).len();
      m.set_engines(Some(det(&[]))); assert_eq!(m.rows(&Config::default()).len(), n); assert_eq!(m.selected, Some(s));
      m.set_engines(None); assert_eq!(m.rows(&Config::default()).len(), n);
    }
}
#[test] fn r_variants() {
    let d = det(&[es("ollama", Status::Available, &["m"])]);
    let mut m = mk(Some("ollama"), None, Some(d)); m.selected = Some(2);
    assert_eq!(key(&mut m, KeyCode::Char('r'), KeyEventKind::Release, KeyModifiers::NONE, false), MenuCommand::None);
    assert_eq!(key(&mut m, KeyCode::Char('r'), KeyEventKind::Press, KeyModifiers::CONTROL, false), MenuCommand::None);
    assert_eq!(key(&mut m, KeyCode::Char('r'), KeyEventKind::Press, KeyModifiers::ALT, false), MenuCommand::None);
    assert_eq!(key(&mut m, KeyCode::Char('r'), KeyEventKind::Repeat, KeyModifiers::NONE, true), MenuCommand::None);
    assert_eq!(key(&mut m, KeyCode::Char('r'), KeyEventKind::Press, KeyModifiers::SHIFT, false), MenuCommand::Refresh); // shift ignored for listed keys
    for s in [0usize,1] { m.selected = Some(s); assert_eq!(p(&mut m,'r'), MenuCommand::None); }
}
#[test] fn space_enter_arrows_on_ai() {
    let d = det(&[es("ollama", Status::Available, &["m"]), es("claude", Status::Available, &["default"])]);
    let mut m = mk(None, None, Some(d)); m.selected = Some(2);
    key(&mut m, KeyCode::Char(' '), KeyEventKind::Press, KeyModifiers::NONE, false);
    assert_eq!(m.ai_draft().engine.as_deref(), Some("ollama"));
    key(&mut m, KeyCode::Right, KeyEventKind::Repeat, KeyModifiers::NONE, true);
    assert_eq!(m.ai_draft().engine.as_deref(), Some("claude"));
    key(&mut m, KeyCode::Left, KeyEventKind::Press, KeyModifiers::NONE, false);
    assert_eq!(m.ai_draft().engine.as_deref(), Some("ollama"));
    assert_eq!(key(&mut m, KeyCode::Enter, KeyEventKind::Press, KeyModifiers::NONE, false), MenuCommand::Save);
}
#[test] fn edits_revert_equal() {
    let d = det(&[es("ollama", Status::Available, &["a","b"])]);
    let mut m = mk(Some("ollama"), Some("a"), Some(d)); m.selected = Some(3);
    p(&mut m,'l'); assert_eq!(m.edits(&Config::default()).len(), 2);
    p(&mut m,'h'); assert_eq!(m.edits(&Config::default()).len(), 0);
}
#[test] fn saved_model_lost_on_roundtrip_engine() {
    let d = det(&[es("ollama", Status::Available, &["a"])]);
    let mut m = mk(Some("codex"), Some("x"), Some(d)); m.selected = Some(2);
    p(&mut m,'l'); p(&mut m,'h'); p(&mut m,'h'); p(&mut m,'l'); // back on codex
    assert_eq!(m.ai_draft(), cfg(Some("codex"), Some("x")), "returning to saved engine loses saved model");
}
#[test] fn engine_unavailable_models_with_draft_model() {
    // saved engine ollama detected NotRunning, model saved m: model shown not found
    let d = det(&[es("ollama", Status::NotRunning, &[])]);
    let m = mk(Some("ollama"), Some("m"), Some(d));
    assert_eq!(vals(&m)[2..5], ["ollama (not detected)","m · not found","not running"]);
}
#[test] fn status_unknown_id_pending() {
    let m = mk(Some("zzz"), None, None); assert_eq!(vals(&m)[2..5], ["zzz (checking)","none","detecting…"]);
    let m = mk(Some("zzz"), None, Some(det(&[]))); assert_eq!(vals(&m)[2..5], ["zzz (not detected)","none","not detected"]);
    let m = mk(Some("claude"), None, Some(Detection::default())); assert_eq!(vals(&m)[2..5], ["claude (not detected)","none","unknown"]);
}
#[test] fn no_ai_section_unchanged() {
    let m = MenuState::open(&Config::default());
    assert_eq!(m.rows(&Config::default()).len(), 4);
}

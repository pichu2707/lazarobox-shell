//! Built-in per-model profiles for the Ollama engine (openspec
//! `local-multistep`, S3). A row tunes one model family from measured numbers;
//! the table ships empty and gains a row only with a before and after table of
//! `local-model-eval`. It lives in code and is read from no file.

/// How a row names the models it governs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    /// The full lowercase model name, namespace removed.
    Exact(&'static str),
    /// The name before the first `:`, by equality (not a prefix).
    Family(&'static str),
}

/// What a row changes for its models. `None` and `true` for `reminders` keep
/// today's behaviour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModelProfile {
    pub key: Key,
    /// `think` sent as a top-level boolean; unset sends nothing.
    pub think: Option<bool>,
    /// Replaces the round limit of the turn.
    pub rounds: Option<usize>,
    /// Appended to the system prompt, after the pinned one.
    pub addendum: Option<&'static str>,
    /// Whether the end-of-turn reminders (`go_on`, step check) run.
    pub reminders: bool,
}

/// The rows. Empty until measurements justify one.
pub const PROFILES: &[ModelProfile] = &[];

/// The row of `model` in [`PROFILES`].
pub fn profile_for(model: &str) -> Option<&'static ModelProfile> {
    profile_in(PROFILES, model)
}

/// The row of `model` in `table`: an exact row wins over a family row.
pub fn profile_in<'a>(table: &'a [ModelProfile], model: &str) -> Option<&'a ModelProfile> {
    let name = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    let family = name.split(':').next().unwrap_or(&name);
    table
        .iter()
        .find(|row| matches!(row.key, Key::Exact(key) if key == name))
        .or_else(|| {
            table
                .iter()
                .find(|row| matches!(row.key, Key::Family(key) if key == family))
        })
}

/// `system` with the addendum of `row` after it.
pub fn head(system: &str, row: Option<&ModelProfile>) -> String {
    match row.and_then(|row| row.addendum) {
        Some(addendum) if system.is_empty() => addendum.to_owned(),
        Some(addendum) => format!("{system}\n\n{addendum}"),
        None => system.to_owned(),
    }
}

//! Note types whose cards a script makes.
//!
//! `generator = "Poem.rhai"` in a note type's TOML names a [Rhai](https://rhai.rs)
//! script beside it in `note-types/`. Its `cards(note)` takes the note's fields as a map
//! by name, empty when not given, and returns an array of cards:
//!
//! ```rhai
//! fn cards(note) {
//!     [#{ front: note.Word, back: note.Meaning, key: note.Word }]
//! }
//! ```
//!
//! Each card is a map with `front` and `back` and, optionally, `key`: the text its id
//! comes from in place of its front, so a card can keep its history when its front
//! changes. A card with an empty side is left out, as with a rule. Scripts can't import
//! modules, and a run is capped, so loading a deck stays quick and makes the same cards
//! each time.

use std::sync::Arc;

use rhai::{AST, Array, Dynamic, Engine, Map, Scope};

/// Steps a script may take for one note before it's stopped.
const MAX_OPERATIONS: u64 = 1_000_000;

/// A note type's compiled script.
#[derive(Clone)]
pub(crate) struct Generator {
    /// The script's file name, for messages.
    file: String,
    engine: Arc<Engine>,
    ast: Arc<AST>,
}

impl std::fmt::Debug for Generator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Generator").field("file", &self.file).finish_non_exhaustive()
    }
}

/// One card a script made.
#[derive(Debug, PartialEq)]
pub(crate) struct Generated {
    pub front: String,
    pub back: String,
    pub key: Option<String>,
}

fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_module_resolver(rhai::module_resolvers::DummyModuleResolver::new());
    e.disable_symbol("eval");
    e.on_print(|_| {});
    e.on_debug(|_, _, _| {});
    e.set_max_operations(MAX_OPERATIONS);
    e.set_max_call_levels(64);
    e.set_max_expr_depths(64, 64);
    e.set_max_string_size(1 << 20);
    e.set_max_array_size(100_000);
    e.set_max_map_size(10_000);
    e
}

impl Generator {
    /// The script in `file`, or what's wrong with it.
    pub(crate) fn compile(file: &str, source: &str) -> Result<Generator, String> {
        let engine = engine();
        let ast = engine.compile(source).map_err(|e| format!("`{file}`: {e}"))?;
        if !ast.iter_functions().any(|f| f.name == "cards" && f.params.len() == 1) {
            return Err(format!("`{file}` has no `fn cards(note)`"));
        }
        Ok(Generator { file: file.to_string(), engine: Arc::new(engine), ast: Arc::new(ast) })
    }

    /// The cards for a note with these fields, by name.
    pub(crate) fn run(&self, fields: &[(&str, String)]) -> Result<Vec<Generated>, String> {
        let file = &self.file;
        let note: Map = fields.iter().map(|(name, value)| ((*name).into(), Dynamic::from(value.clone()))).collect();
        let cards: Array = self.engine.call_fn(&mut Scope::new(), &self.ast, "cards", (note,)).map_err(|e| format!("`{file}`: {e}"))?;
        let mut out = Vec::new();
        for (i, card) in cards.into_iter().enumerate() {
            let n = i + 1;
            let type_name = card.type_name();
            let Some(mut card) = card.try_cast::<Map>() else {
                return Err(format!("`{file}`: card {n} is a {type_name}, not a map like #{{ front: …, back: … }}"));
            };
            let mut text = |name: &str| -> Result<Option<String>, String> {
                match card.remove(name) {
                    None => Ok(None),
                    Some(v) => v.into_string().map(Some).map_err(|t| format!("`{file}`: card {n}'s `{name}` is a {t}, not a string")),
                }
            };
            let (front, back, key) = (text("front")?, text("back")?, text("key")?);
            if let Some(other) = card.keys().next() {
                return Err(format!("`{file}`: card {n} has `{other}`; cards take `front`, `back` and `key`"));
            }
            let (Some(front), Some(back)) = (front, back) else {
                return Err(format!("`{file}`: card {n} needs a `front` and a `back`"));
            };
            let (front, back) = (front.trim().to_string(), back.trim().to_string());
            if !front.is_empty() && !back.is_empty() {
                out.push(Generated { front, back, key: key.filter(|k| !k.trim().is_empty()) });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str, fields: &[(&str, &str)]) -> Result<Vec<Generated>, String> {
        let fields: Vec<(&str, String)> = fields.iter().map(|(k, v)| (*k, v.to_string())).collect();
        Generator::compile("Test.rhai", script)?.run(&fields)
    }

    #[test]
    fn makes_cards_from_fields() {
        let script = r#"fn cards(note) { [#{ front: note.Word, back: note.Meaning, key: "k" }, #{ front: note.Meaning, back: "" }] }"#;
        let cards = run(script, &[("Word", "uno"), ("Meaning", "one")]).unwrap();
        assert_eq!(cards, [Generated { front: "uno".into(), back: "one".into(), key: Some("k".into()) }]);
    }

    #[test]
    fn reports_problems() {
        assert_eq!(Generator::compile("T.rhai", "fn other(x) { x }").unwrap_err(), "`T.rhai` has no `fn cards(note)`");
        assert!(Generator::compile("T.rhai", "fn cards(note) {").unwrap_err().starts_with("`T.rhai`: "));
        assert!(run("fn cards(note) { [1] }", &[]).unwrap_err().contains("card 1 is a i64"));
        assert!(run("fn cards(note) { [#{ front: \"a\" }] }", &[]).unwrap_err().contains("needs a `front` and a `back`"));
        assert!(run("fn cards(note) { [#{ front: \"a\", back: \"b\", fornt: 1 }] }", &[]).unwrap_err().contains("has `fornt`"));
        assert!(run("fn cards(note) { [#{ front: 1, back: \"b\" }] }", &[]).unwrap_err().contains("`front` is a i64"));
    }

    #[test]
    fn stops_runaway_scripts() {
        let err = run("fn cards(note) { loop {} }", &[]).unwrap_err();
        assert!(err.contains("Too many operations"), "{err}");
        assert!(Generator::compile("T.rhai", "import \"x\" as x; fn cards(note) { [] }").unwrap().run(&[]).is_err());
    }
}

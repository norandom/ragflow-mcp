//! Ported from mmhmem, `src/setup/edit/toml_json.rs` of that project
//! (Apache-2.0): a read-only JSON view of one TOML item. The install record
//! hashes the whole table of the installer, including keys the user added,
//! so it needs every key, not the lossy [`super::McpServerEntry`].
//!
//! Conversion rule: tables, inline tables and dotted keys become objects;
//! arrays of tables become arrays of objects; strings, integers and booleans
//! map directly; floats become `{"$float":"<Rust Debug repr>"}` and
//! date-times `{"$datetime":"<TOML text>"}`, so no TOML type is confused
//! with a JSON string or loses precision. Layout, comments and the order of
//! the keys are not part of the result: the keys of every object come out
//! sorted, whatever their order in the document.

use serde_json::Value as Json;
use toml_edit::{Item, Value};

use super::{TomlEditError, item_at, parse};

/// The item at `path` as JSON (see the module rule), or `None` when it is
/// absent. Errors carry positions only.
pub fn get_item_json(input: &str, path: &[&str]) -> Result<Option<Json>, TomlEditError> {
    if path.is_empty() {
        return Err(TomlEditError::EmptyPath);
    }
    let doc = parse(input)?;
    let Some(item) = item_at(doc.as_item(), path).filter(|item| !item.is_none()) else {
        return Ok(None);
    };
    let mut value = item_json(item);
    // `serde_json` keeps the order of insertion in this crate; without the
    // sort the view would carry the order of the keys in the document.
    value.sort_all_objects();
    Ok(Some(value))
}

fn item_json(item: &Item) -> Json {
    match item {
        Item::None => Json::Null,
        Item::Value(v) => value_json(v),
        Item::Table(t) => Json::Object(
            t.iter()
                .map(|(k, v)| (k.to_owned(), item_json(v)))
                .collect(),
        ),
        Item::ArrayOfTables(a) => Json::Array(
            a.iter()
                .map(|t| {
                    Json::Object(
                        t.iter()
                            .map(|(k, v)| (k.to_owned(), item_json(v)))
                            .collect(),
                    )
                })
                .collect(),
        ),
    }
}

fn value_json(value: &Value) -> Json {
    let tagged = |tag: &str, text: String| {
        Json::Object([(tag.to_owned(), Json::String(text))].into_iter().collect())
    };
    match value {
        Value::String(s) => Json::String(s.value().clone()),
        Value::Integer(i) => Json::from(*i.value()),
        Value::Float(f) => tagged("$float", format!("{:?}", f.value())),
        Value::Boolean(b) => Json::Bool(*b.value()),
        Value::Datetime(d) => tagged("$datetime", d.value().to_string()),
        Value::Array(a) => Json::Array(a.iter().map(value_json).collect()),
        Value::InlineTable(t) => Json::Object(
            t.iter()
                .map(|(k, v)| (k.to_owned(), value_json(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    //! Tests of the JSON view: every key comes through with its type, and
    //! neither a comment nor the layout nor the order of the keys is part of
    //! the result.

    use super::*;
    use serde_json::json;

    /// `[mcp_servers.ragflow]`: the entry of Codex in `config.toml`.
    const P: &[&str] = &["mcp_servers", "ragflow"];

    /// The binary as the installer places it on Linux and macOS.
    const BINARY: &str = "/home/user/.local/bin/ragflow-claude-mcp";

    #[test]
    fn get_item_json_returns_every_key_and_typed_values() {
        let doc = format!(
            "[mcp_servers.ragflow]\ncommand = \"{BINARY}\" # c\ntool_timeout_sec = 1.5\nenv = {{ K = \"v\" }}\nwhen = 1979-05-27\n"
        );
        let value = get_item_json(&doc, P).unwrap().unwrap();
        assert_eq!(
            value,
            json!({
                "command": BINARY,
                "tool_timeout_sec": {"$float": "1.5"},
                "env": {"K": "v"},
                "when": {"$datetime": "1979-05-27"}
            })
        );
        let dotted = "mcp_servers.ragflow.command = \"c\"\n";
        assert_eq!(
            get_item_json(dotted, P).unwrap(),
            Some(json!({"command": "c"}))
        );
        assert_eq!(
            get_item_json(dotted, &["mcp_servers", "ragflow", "command"]).unwrap(),
            Some(json!("c"))
        );
        assert_eq!(get_item_json("x = 1\n", P).unwrap(), None);
        assert_eq!(get_item_json("x = 1\n", &[]), Err(TomlEditError::EmptyPath));
        assert!(matches!(
            get_item_json("[[[", P),
            Err(TomlEditError::Syntax { .. })
        ));
    }

    #[test]
    fn the_view_drops_the_comments_the_layout_and_the_order_of_the_keys() {
        let messy = "# top\n\n[mcp_servers.ragflow]   # the server\n  command = \"x\"   # inline\n\n  args = [\n    \"a\",   # first\n    \"b\",\n  ]\n\n  [mcp_servers.ragflow.env]  # variables\n  K = \"v\"\n";
        let tidy = "[mcp_servers.ragflow]\nargs = [\"a\", \"b\"]\ncommand = \"x\"\n\n[mcp_servers.ragflow.env]\nK = \"v\"\n";
        let view = get_item_json(messy, P).unwrap().unwrap();
        assert_eq!(
            view,
            json!({"args": ["a", "b"], "command": "x", "env": {"K": "v"}})
        );
        // Serialized, both views are the same text.
        let text = view.to_string();
        assert_eq!(text, r#"{"args":["a","b"],"command":"x","env":{"K":"v"}}"#);
        assert_eq!(text, get_item_json(tidy, P).unwrap().unwrap().to_string());
        // The view of a leaf and of an absent path.
        assert_eq!(
            get_item_json(messy, &["mcp_servers", "ragflow", "command"]).unwrap(),
            Some(json!("x"))
        );
        assert_eq!(
            get_item_json(messy, &["mcp_servers", "other"]).unwrap(),
            None
        );
    }

    #[test]
    fn every_toml_type_has_its_own_json_shape() {
        let doc = "[mcp_servers.ragflow]\ns = \"x\"\ni = -7\nb = true\nt = 07:32:00\nf = inf\nlist = [1, \"two\", [3]]\ninline = { a = 1, b = { c = 2 } }\n\n[mcp_servers.ragflow.sub]\nd = 1979-05-27T07:32:00Z\n";
        assert_eq!(
            get_item_json(doc, P).unwrap(),
            Some(json!({
                "s": "x",
                "i": -7,
                "b": true,
                "t": {"$datetime": "07:32:00"},
                "f": {"$float": "inf"},
                "list": [1, "two", [3]],
                "inline": {"a": 1, "b": {"c": 2}},
                "sub": {"d": {"$datetime": "1979-05-27T07:32:00Z"}}
            }))
        );
    }

    #[test]
    fn an_array_of_tables_becomes_an_array() {
        let doc = "[[mcp_servers.ragflow]]\ncommand = \"a\"\n\n[[mcp_servers.ragflow]]\ncommand = \"b\"\n";
        assert_eq!(
            get_item_json(doc, P).unwrap(),
            Some(json!([{"command": "a"}, {"command": "b"}]))
        );
    }

    #[test]
    fn errors_carry_a_position_and_never_the_text() {
        let input = "ok = 1\ntoken = sk-SECRET123 oops\n";
        let err = get_item_json(input, P).unwrap_err();
        assert!(
            matches!(err, TomlEditError::Syntax { line: 2, .. }),
            "{err:?}"
        );
        assert!(!err.to_string().contains("SECRET"), "{err}");
        assert!(!format!("{err:?}").contains("SECRET"), "{err:?}");
        let duplicate = "[mcp_servers.ragflow]\n\n[mcp_servers.ragflow]\n";
        assert_eq!(
            get_item_json(duplicate, P),
            Err(TomlEditError::DuplicateTable {
                line: 3,
                column: 14,
                is_ragflow: true,
            })
        );
    }
}

//! Ported from mmhmem, `src/setup/edit/toml_keys.rs` of that project
//! (Apache-2.0): key-only removal from one TOML table. The installer takes
//! out the keys it owns and leaves keys the user added inside its table
//! byte-identical.

use toml_edit::{DocumentMut, TableLike};

use super::{TomlEditError, checked, parse_error, remove_table};

/// `input` without `keys` of the table at `path`. Every other key, comment
/// and blank line stays as it is. A table left without keys is removed
/// whole (with its sub-tables, see [`remove_table`]); an absent table gives
/// the input unchanged.
pub fn remove_keys(input: &str, path: &[&str], keys: &[&str]) -> Result<String, TomlEditError> {
    if path.is_empty() {
        return Err(TomlEditError::EmptyPath);
    }
    let crlf = input.contains("\r\n");
    if crlf && input.replace("\r\n", "").contains('\n') {
        return Err(TomlEditError::MixedLineEndings);
    }
    let lf = input.replace("\r\n", "\n");
    let mut doc: DocumentMut = lf.parse().map_err(|e| parse_error(&lf, &e))?;
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    for seg in path {
        let Some(item) = table.get_mut(seg) else {
            return Ok(input.to_owned());
        };
        table = item
            .as_table_like_mut()
            .ok_or(TomlEditError::UnsupportedLayout)?;
    }
    if table.iter().all(|(k, _)| keys.contains(&k)) {
        return remove_table(input, path);
    }
    for key in keys {
        table.remove(key);
    }
    let text = doc.to_string();
    checked(if crlf {
        text.replace('\n', "\r\n")
    } else {
        text
    })
}

#[cfg(test)]
mod tests {
    //! Tests of the key-only removal: the keys named go with their lines,
    //! every other byte stays, and a table left empty goes whole.

    use super::*;
    use crate::setup::edit::toml::validate;

    /// `[mcp_servers.ragflow]`: the entry of Codex in `config.toml`.
    const PATH: [&str; 2] = ["mcp_servers", "ragflow"];

    /// The keys of the table beside `env`.
    const KEYS: [&str; 2] = ["command", "args"];

    #[test]
    fn only_managed_keys_go_and_user_keys_stay_byte_identical() {
        let input = "model = \"o3\" # mine\r\n\r\n[mcp_servers.ragflow]\r\ncommand = \"/bin/ragflow\"\r\nargs = [\"stdio\"]\r\ntool_timeout_sec = 60 # long\r\n\r\n[other]\r\nx = 1\r\n";
        let out = remove_keys(input, &PATH, &KEYS).unwrap();
        assert_eq!(
            out,
            "model = \"o3\" # mine\r\n\r\n[mcp_servers.ragflow]\r\ntool_timeout_sec = 60 # long\r\n\r\n[other]\r\nx = 1\r\n"
        );
    }

    #[test]
    fn a_table_with_only_managed_keys_is_removed_whole() {
        let input = "a = 1\n\n[mcp_servers.ragflow]\ncommand = \"m\"\nargs = [\"stdio\"]\n";
        assert_eq!(remove_keys(input, &PATH, &KEYS).unwrap(), "a = 1\n");
    }

    #[test]
    fn a_table_without_keys_is_removed_whole() {
        let input = "a = 1\n\n[mcp_servers.ragflow]\n\n[z]\nq = 2\n";
        assert_eq!(
            remove_keys(input, &PATH, &KEYS).unwrap(),
            "a = 1\n\n[z]\nq = 2\n"
        );
    }

    #[test]
    fn an_absent_table_leaves_the_input_unchanged() {
        let input = "a = 1\n";
        assert_eq!(remove_keys(input, &PATH, &KEYS).unwrap(), input);
    }

    #[test]
    fn an_absent_key_changes_nothing() {
        let input = "[mcp_servers.ragflow]\ncwd = \"/tmp\"\n";
        assert_eq!(remove_keys(input, &PATH, &KEYS).unwrap(), input);
    }

    #[test]
    fn a_sub_table_counts_as_a_user_key() {
        let input = "[mcp_servers.ragflow]\ncommand = \"m\"\nargs = []\n\n[mcp_servers.ragflow.env]\nK = \"v\"\n";
        let out = remove_keys(input, &PATH, &KEYS).unwrap();
        assert!(!out.contains("command"));
        assert!(out.contains("[mcp_servers.ragflow.env]\nK = \"v\"\n"));
    }

    #[test]
    fn a_key_of_the_env_table_goes_and_the_other_variable_stays() {
        let input = "[mcp_servers.ragflow]\ncommand = \"m\"\n\n[mcp_servers.ragflow.env]\nRAGFLOW_CONFIG_PATH = \"/settings.json\"\nTOKEN = \"x\" # mine\n";
        let out = remove_keys(
            input,
            &["mcp_servers", "ragflow", "env"],
            &["RAGFLOW_CONFIG_PATH"],
        )
        .unwrap();
        assert_eq!(
            out,
            "[mcp_servers.ragflow]\ncommand = \"m\"\n\n[mcp_servers.ragflow.env]\nTOKEN = \"x\" # mine\n"
        );
    }

    #[test]
    fn mixed_line_endings_are_refused() {
        let input = "[mcp_servers.ragflow]\r\ncommand = \"m\"\nargs = []\r\n";
        assert_eq!(
            remove_keys(input, &PATH, &KEYS),
            Err(TomlEditError::MixedLineEndings)
        );
    }

    #[test]
    fn invalid_input_names_the_line_and_the_column() {
        let input = "ok = 1\ntoken = sk-SECRET123 oops\n";
        let err = remove_keys(input, &PATH, &KEYS).unwrap_err();
        // The same error as every other function of the module gives.
        assert_eq!(err, validate(input).unwrap_err());
        assert!(
            matches!(err, TomlEditError::Syntax { line: 2, .. }),
            "{err:?}"
        );
        assert!(!err.to_string().contains("SECRET"), "{err}");
    }

    #[test]
    fn a_dotted_or_inline_layout_is_unsupported() {
        for input in [
            "mcp_servers.ragflow.command = \"m\"\n",
            "[mcp_servers]\nragflow = { command = \"m\" }\n",
        ] {
            assert_eq!(
                remove_keys(input, &PATH, &KEYS),
                Err(TomlEditError::UnsupportedLayout),
                "{input}"
            );
        }
    }
}

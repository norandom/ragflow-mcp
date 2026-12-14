//! ``ToolError``, the one error type behind every failed tool call (Table 2).

use std::fmt;

/// Every way a tool call fails.
///
/// Its [`Display`](ToolError) text is what the client gets for the failed call.
/// The server never answers a failed call with a protocol error (criterion 1.8 of
/// the requirements).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    /// An argument failed validation.
    Validation(String),
    /// A dataset name matched no dataset; `available` holds the cached dataset names.
    DatasetNotFound {
        /// The name that matched no dataset.
        name: String,
        /// The cached dataset names, in the order the text of v0.2.1 lists them.
        available: Vec<String>,
    },
    /// RAGFlow answered with an error status or an unusable body.
    Api(String),
    /// RAGFlow could not be reached.
    Connection(String),
    /// The configuration is missing or invalid.
    Configuration(String),
    /// Any other failure.
    Other(String),
}

impl ToolError {
    /// The text the client gets for the failed call: Table 2 of the requirements.
    #[must_use]
    pub fn tool_text(&self) -> String {
        match self {
            Self::Validation(message) => format!("Validation Error: {message}"),
            Self::DatasetNotFound { name, available } => not_found_text(name, available),
            Self::Api(message) | Self::Connection(message) => format!("API Error: {message}"),
            Self::Configuration(message) => format!("Configuration Error: {message}"),
            Self::Other(message) => format!("Error: {message}"),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.tool_text())
    }
}

impl std::error::Error for ToolError {}

/// The not-found message of v0.2.1: the list of names appears only when it is not empty.
fn not_found_text(name: &str, available: &[String]) -> String {
    let mut text = format!("Dataset '{name}' not found");
    if !available.is_empty() {
        text.push_str(". Available datasets: ");
        text.push_str(&python_list(available));
    }
    text
}

/// The text Python prints for a list of strings: `['Finance', 'Legal']`.
fn python_list(items: &[String]) -> String {
    let mut text = String::from("[");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        python_string(&mut text, item);
    }
    text.push(']');
    text
}

/// Format and private use characters: the categories `Cf` and `Co` of Unicode 15.0,
/// the data Python 3.12 prints with. Unassigned code points, also Other, are not listed.
const FORMAT_AND_PRIVATE_USE: [(u32, u32); 24] = [
    (0xAD, 0xAD),
    (0x600, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70F, 0x70F),
    (0x890, 0x891),
    (0x8E2, 0x8E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xE000, 0xF8FF),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
    (0xF0000, 0xFFFFD),
    (0x100000, 0x10FFFD),
];

/// Whether Python prints the character as it is: every category but Other and
/// Separator, and the space (`str.isprintable`). An unassigned code point is Other
/// in Python, which prints it as an escape; here it prints as it is.
fn is_printable_in_python(character: char) -> bool {
    if character == ' ' {
        return true;
    }
    let code = character as u32;
    // `is_control` covers Cc and `is_whitespace` the separators Zl, Zp and Zs.
    !(character.is_control()
        || character.is_whitespace()
        || FORMAT_AND_PRIVATE_USE
            .iter()
            .any(|&(first, last)| first <= code && code <= last))
}

/// Appends Python's `repr` of one string: single quotes, unless the text holds a
/// single quote and no double quote; non-printable characters become escapes.
fn python_string(out: &mut String, text: &str) {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    out.push(quote);
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\'' if quote == '\'' => out.push_str("\\'"),
            '"' if quote == '"' => out.push_str("\\\""),
            _ if !is_printable_in_python(character) => escape_unicode(out, character as u32),
            _ => out.push(character),
        }
    }
    out.push(quote);
}

/// Appends Python's escape of a non-printable character: `\x`, `\u` or `\U`.
fn escape_unicode(out: &mut String, code: u32) {
    if code < 0x100 {
        out.push_str(&format!("\\x{code:02x}"));
    } else if code < 0x10000 {
        out.push_str(&format!("\\u{code:04x}"));
    } else {
        out.push_str(&format!("\\U{code:08x}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What v0.2.1 answers for each variant (Table 2 of the requirements).
    #[test]
    fn text_of_every_variant() {
        let cases = [
            (
                ToolError::Validation("bad id".into()),
                "Validation Error: bad id",
            ),
            (
                ToolError::DatasetNotFound {
                    name: "Finance".into(),
                    available: vec![],
                },
                "Dataset 'Finance' not found",
            ),
            (
                ToolError::Api("RAGFlow API error: Unauthorized".into()),
                "API Error: RAGFlow API error: Unauthorized",
            ),
            (
                ToolError::Connection("Failed to connect".into()),
                "API Error: Failed to connect",
            ),
            (
                ToolError::Configuration("No key".into()),
                "Configuration Error: No key",
            ),
            (ToolError::Other("unexpected".into()), "Error: unexpected"),
        ];
        for (error, text) in &cases {
            assert_eq!(error.tool_text(), *text);
            assert_eq!(error.to_string(), *text, "Display is the text of the table");
        }
    }

    /// Messages of v0.2.1's `DatasetNotFoundError`, taken from the class of commit ed6c753
    /// with Python 3.12 on 2026-12-14: the names as v0.2.1 lists them, with quotes,
    /// backslashes, control characters, separators and non-printable characters escaped.
    /// Characters outside ASCII are `\u` escapes here.
    const NOT_FOUND_VECTORS: &str = r#"[
{"available": ["Finance", "Legal"], "text": "Dataset 'Missing' not found. Available datasets: ['Finance', 'Legal']"},
{"available": ["demo kb", "KB 002", "KB 003"], "text": "Dataset 'Missing' not found. Available datasets: ['demo kb', 'KB 002', 'KB 003']"},
{"available": ["it's", "say \"hi\"", "line\nbreak", "emoji \ud83d\ude00 face"], "text": "Dataset 'Missing' not found. Available datasets: [\"it's\", 'say \"hi\"', 'line\\nbreak', 'emoji \ud83d\ude00 face']"},
{"available": [], "text": "Dataset 'Missing' not found"},
{"available": ["Finance"], "text": "Dataset 'Missing' not found. Available datasets: ['Finance']"},
{"available": ["it's"], "text": "Dataset 'Missing' not found. Available datasets: [\"it's\"]"},
{"available": ["say \"hi\""], "text": "Dataset 'Missing' not found. Available datasets: ['say \"hi\"']"},
{"available": ["both ' and \" quotes"], "text": "Dataset 'Missing' not found. Available datasets: ['both \\' and \" quotes']"},
{"available": ["back\\slash"], "text": "Dataset 'Missing' not found. Available datasets: ['back\\\\slash']"},
{"available": ["line\nbreak"], "text": "Dataset 'Missing' not found. Available datasets: ['line\\nbreak']"},
{"available": ["tab\there"], "text": "Dataset 'Missing' not found. Available datasets: ['tab\\there']"},
{"available": ["carriage\rreturn"], "text": "Dataset 'Missing' not found. Available datasets: ['carriage\\rreturn']"},
{"available": ["nul\u0000 byte"], "text": "Dataset 'Missing' not found. Available datasets: ['nul\\x00 byte']"},
{"available": ["del\u007f char"], "text": "Dataset 'Missing' not found. Available datasets: ['del\\x7f char']"},
{"available": ["c1\u009f control"], "text": "Dataset 'Missing' not found. Available datasets: ['c1\\x9f control']"},
{"available": ["caf\u00e9"], "text": "Dataset 'Missing' not found. Available datasets: ['caf\u00e9']"},
{"available": ["e\u0301 combining"], "text": "Dataset 'Missing' not found. Available datasets: ['e\u0301 combining']"},
{"available": ["nbsp\u00a0x"], "text": "Dataset 'Missing' not found. Available datasets: ['nbsp\\xa0x']"},
{"available": ["zwj\u200djoin"], "text": "Dataset 'Missing' not found. Available datasets: ['zwj\\u200djoin']"},
{"available": ["line\u2028sep"], "text": "Dataset 'Missing' not found. Available datasets: ['line\\u2028sep']"},
{"available": ["private\ue000use"], "text": "Dataset 'Missing' not found. Available datasets: ['private\\ue000use']"},
{"available": ["ogham\u1680space"], "text": "Dataset 'Missing' not found. Available datasets: ['ogham\\u1680space']"},
{"available": ["emoji \ud83d\ude00 face"], "text": "Dataset 'Missing' not found. Available datasets: ['emoji \ud83d\ude00 face']"},
{"available": ["soft\u00adhyphen"], "text": "Dataset 'Missing' not found. Available datasets: ['soft\\xadhyphen']"},
{"available": [""], "text": "Dataset 'Missing' not found. Available datasets: ['']"}
]"#;

    #[test]
    fn not_found_text_lists_the_names_as_v0_2_1_does() {
        let vectors: Vec<serde_json::Value> =
            serde_json::from_str(NOT_FOUND_VECTORS).expect("the vectors are JSON");
        assert!(vectors.len() >= 25, "a vector was lost: {}", vectors.len());
        for vector in &vectors {
            let available = vector["available"]
                .as_array()
                .expect("available is a list")
                .iter()
                .map(|name| name.as_str().expect("a name is a string").to_owned())
                .collect();
            let error = ToolError::DatasetNotFound {
                name: "Missing".to_owned(),
                available,
            };
            assert_eq!(
                error.tool_text(),
                vector["text"].as_str().expect("text is a string"),
                "{vector}"
            );
        }
    }
}

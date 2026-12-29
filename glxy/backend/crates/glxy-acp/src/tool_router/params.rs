//! Tool parameter types and pure helper functions used by `ToolRouter`.

use schemars::JsonSchema;
use serde::Deserialize;

// ---------------------------------------------------------------------------
// Parameter structs (schemas exposed to the LLM via list_tools)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ShellParams {
    /// Shell command to execute.
    pub command: String,
    /// Directory to run this command in, absolute or relative to the working
    /// directory. Defaults to the working directory, which it does not change.
    pub workdir: Option<String>,
    /// Maximum seconds before the command is killed.
    pub timeout_secs: Option<u64>,
    /// Return a process handle after this many milliseconds. Defaults to 10000. Zero yields immediately.
    pub yield_ms: Option<u64>,
    /// Allocate an interactive terminal for process_write.
    pub tty: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(super) struct InspectParams {
    /// File or directory to inspect. Defaults to the executor working directory.
    pub path: Option<String>,
    /// Literal text to find, case sensitive.
    pub query: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FileReadParams {
    /// Absolute or relative path to read.
    pub path: String,
    /// Line number to start from (1-based).
    #[schemars(range(min = 1))]
    pub line: Option<u32>,
    /// Maximum number of lines to return.
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FileWriteParams {
    /// Path to write.
    pub path: String,
    /// File contents to write.
    pub content: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FileEditParams {
    /// Path to edit.
    pub path: String,
    /// Exact text to find (must match uniquely).
    pub before: String,
    /// Replacement text.
    pub after: String,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Parse tool arguments from a JSON object.
pub(crate) fn parse_args<T: serde::de::DeserializeOwned>(
    arguments: Option<rmcp::model::JsonObject>,
) -> Result<T, String> {
    let value = arguments
        .map(serde_json::Value::Object)
        .ok_or_else(|| "Missing arguments".to_string())?;
    serde_json::from_value(value).map_err(|e| format!("Failed to parse arguments: {e}"))
}

/// Replace the unique occurrence of `before` with `after` in `content`.
/// Returns an error message if there are zero or more than one matches.
pub(crate) fn string_replace(content: &str, before: &str, after: &str) -> Result<String, String> {
    let matches: Vec<_> = content.match_indices(before).collect();
    match matches.len() {
        0 => {
            let hint = find_similar_context(content, before);
            let mut msg = "No match found for the specified text.".to_string();
            if let Some(h) = hint {
                msg.push_str(&format!("\n\nDid you mean:\n```\n{h}\n```"));
            }
            let preview = build_file_preview(content, 20);
            msg.push_str(&format!("\n\nFile preview:\n```\n{preview}\n```"));
            Err(msg)
        }
        1 => Ok(content.replacen(before, after, 1)),
        n => {
            let mut msg =
                format!("Found {n} matches. Provide more context to identify a unique match:\n");
            for (i, (pos, _)) in matches.iter().enumerate().take(2) {
                let line_num = count_lines_before(content, *pos);
                let ctx = get_line_context(content, line_num, 1);
                msg.push_str(&format!(
                    "\nMatch {} (line {line_num}):\n```\n{ctx}\n```",
                    i + 1
                ));
            }
            if n > 2 {
                msg.push_str(&format!("\n\n...and {} more", n - 2));
            }
            Err(msg)
        }
    }
}

fn count_lines_before(content: &str, byte_pos: usize) -> usize {
    content
        .char_indices()
        .take_while(|(i, _)| *i < byte_pos)
        .filter(|(_, c)| *c == '\n')
        .count()
        + 1
}

fn get_line_context(content: &str, target_line: usize, context: usize) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let start = target_line.saturating_sub(context + 1);
    let end = (target_line + context).min(lines.len());
    lines[start..end].join("\n")
}

fn find_similar_context(content: &str, search: &str) -> Option<String> {
    let first_line = search.lines().next()?.trim();
    if first_line.is_empty() {
        return None;
    }
    for (i, line) in content.lines().enumerate() {
        if line.contains(first_line) || first_line.contains(line.trim()) {
            return Some(get_line_context(content, i + 1, 2));
        }
    }
    None
}

fn build_file_preview(content: &str, max_lines: usize) -> String {
    if content.is_empty() {
        return "(file is empty)".to_string();
    }
    let lines: Vec<&str> = content.lines().collect();
    let end = lines.len().min(max_lines);
    let mut preview = lines[..end].join("\n");
    if lines.len() > max_lines {
        preview.push_str(&format!("\n... ({} more lines)", lines.len() - max_lines));
    }
    preview
}

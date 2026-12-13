//! Approval content for tool calls that are not shell commands.
//!
//! The session server asks for approval with the tool's display name and the
//! arguments the model sent. A request that carries a `command` gets the exec
//! prompt. Every other tool shows its name and arguments as they are, so a file
//! write is never presented as a shell command.

use ratatui::style::Stylize;
use ratatui::text::Line;
use serde_json::Value;

/// Argument lines shown in the inline prompt. The full-screen view shows all.
const MAX_PROMPT_ARGUMENT_LINES: usize = 12;

/// The tool's name followed by one `key: value` entry per argument, in the
/// order the model sent them. String values keep their line breaks, and other
/// values are shown as JSON.
pub(crate) fn tool_call_lines(tool: Option<&str>, arguments: Option<&Value>) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(tool) = tool {
        lines.push(vec!["Tool: ".into(), tool.to_string().bold()].into());
    }
    let Some(arguments) = arguments else {
        return lines;
    };
    let Value::Object(arguments) = arguments else {
        lines.push(Line::from(arguments.to_string()));
        return lines;
    };
    if !lines.is_empty() && !arguments.is_empty() {
        lines.push(Line::from(""));
    }
    for (key, value) in arguments {
        let text = match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let mut value_lines = text.split('\n');
        let first = value_lines.next().unwrap_or_default().to_string();
        lines.push(vec![format!("{key}: ").dim(), first.into()].into());
        lines.extend(value_lines.map(|line| Line::from(format!("  {line}"))));
    }
    lines
}

/// `lines` cut to fit an inline prompt, ending with a note of what was left out.
pub(crate) fn truncate_for_prompt(mut lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    if lines.len() > MAX_PROMPT_ARGUMENT_LINES {
        let hidden = lines.len() - MAX_PROMPT_ARGUMENT_LINES;
        lines.truncate(MAX_PROMPT_ARGUMENT_LINES);
        lines.push(
            format!("… {hidden} more lines (ctrl + a to view all)")
                .dim()
                .into(),
        );
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    fn plain(lines: &[Line<'_>]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn shows_the_tool_and_each_argument() {
        let arguments = json!({
            "content": "first\nsecond",
            "path": "notes.txt",
            "mode": 420,
        });
        let lines = tool_call_lines(Some("executor-tools: write"), Some(&arguments));
        assert_eq!(
            plain(&lines),
            vec![
                "Tool: executor-tools: write",
                "",
                "content: first",
                "  second",
                "path: notes.txt",
                "mode: 420",
            ]
        );
    }

    #[test]
    fn truncates_long_arguments_for_the_prompt() {
        let content = (1..=20)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let arguments = json!({ "content": content });
        let lines = truncate_for_prompt(tool_call_lines(None, Some(&arguments)));
        let mut expected = vec!["content: 1".to_string()];
        expected.extend((2..=12).map(|n| format!("  {n}")));
        expected.push("… 8 more lines (ctrl + a to view all)".to_string());
        assert_eq!(plain(&lines), expected);
    }
}

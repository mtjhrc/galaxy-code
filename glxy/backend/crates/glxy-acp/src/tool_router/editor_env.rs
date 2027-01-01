//! Warn when a shell command overrides the executor's managed editor.
//!
//! The executor points `EDITOR`, `VISUAL`, `GIT_EDITOR` and
//! `GIT_SEQUENCE_EDITOR` at its editor helper so interactive commands pause
//! for the model. A command that assigns one of these variables defeats the
//! helper for its own invocation. Detection is textual and best-effort:
//! assignments inside quotes or nested scripts also trigger the warning.

/// Environment variables the executor points at its managed editor helper.
const MANAGED_VARIABLES: [&str; 4] = ["EDITOR", "VISUAL", "GIT_EDITOR", "GIT_SEQUENCE_EDITOR"];

/// Return a warning for the model when `command` assigns a managed editor
/// variable, overriding the helper for that invocation.
pub(crate) fn override_warning(command: &str) -> Option<String> {
    let assigned: Vec<&str> = MANAGED_VARIABLES
        .into_iter()
        .filter(|variable| assigns(command, variable))
        .collect();
    if assigned.is_empty() {
        return None;
    }
    let variables = assigned.join(", ");
    Some(format!(
        "Warning: command assigns {variables}, which overrides the executor's managed editor for this invocation; an interactive editor will not pause for you. Omit EDITOR, VISUAL, GIT_EDITOR and GIT_SEQUENCE_EDITOR to use the managed editor: a blocked command reports state \"waiting_for_editor\" with an editor:// path — edit the draft with the file tools, then call close_editor with action \"save\" or \"abort\"."
    ))
}

/// Check for `VARIABLE=` at a word boundary so `MY_EDITOR=` and the
/// `EDITOR=` suffix inside `GIT_SEQUENCE_EDITOR=` do not match `EDITOR`.
fn assigns(command: &str, variable: &str) -> bool {
    let needle = format!("{variable}=");
    command
        .match_indices(needle.as_str())
        .any(|(index, _)| index == 0 || !is_identifier_byte(command.as_bytes()[index - 1]))
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::override_warning;
    use pretty_assertions::assert_eq;

    #[test]
    fn warns_on_each_managed_variable_assignment() {
        for (command, variable) in [
            ("EDITOR=true git rebase -i HEAD~3", "EDITOR"),
            ("export VISUAL=code; git commit", "VISUAL"),
            ("env GIT_EDITOR=true git commit --amend", "GIT_EDITOR"),
            ("GIT_SEQUENCE_EDITOR=: git rebase -i", "GIT_SEQUENCE_EDITOR"),
            ("git config x y; EDITOR=: git commit", "EDITOR"),
        ] {
            let warning =
                override_warning(command).unwrap_or_else(|| panic!("no warning for {command}"));
            assert!(
                warning.starts_with(&format!("Warning: command assigns {variable},")),
                "{warning}"
            );
        }
    }

    #[test]
    fn lists_every_assigned_variable_in_order() {
        let warning = override_warning("VISUAL=true EDITOR=true git commit").unwrap();
        assert!(
            warning.starts_with("Warning: command assigns EDITOR, VISUAL,"),
            "{warning}"
        );
    }

    #[test]
    fn stays_quiet_without_assignments() {
        for command in [
            "git rebase -i HEAD~3",
            "echo MY_EDITOR=1",
            "export MY_GIT_EDITOR=1",
            "printf 'EDITOR' | grep EDITOR",
            "vim message",
        ] {
            assert_eq!(override_warning(command), None, "{command}");
        }
    }

    #[test]
    fn quoted_mentions_warn_by_design() {
        // Textual detection cannot tell an assignment from a quoted mention.
        assert!(override_warning("echo \"EDITOR=1\"").is_some());
    }
}

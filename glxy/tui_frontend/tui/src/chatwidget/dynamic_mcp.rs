//! Session-scoped MCP commands. Plain /mcp still shows configured tools.
use glxy_sdk::custom_requests::DynamicMcpAction;
use glxy_sdk::custom_requests::DynamicMcpEndpoint;
use ratatui::style::Stylize;
use ratatui::text::Line;

use super::ChatWidget;
use crate::app_event::AppEvent;

const USAGE: &str = "/mcp list\n/mcp connect <executor-id> <name> stdio <command> [args...]\n/mcp connect <executor-id> <name> http <url>\n/mcp disconnect <name>";

fn parse_action(args: &str) -> Result<DynamicMcpAction, &'static str> {
    let words = shlex::split(args).ok_or("Check the quotes and escapes in /mcp arguments.")?;
    match words.as_slice() {
        [op] if op == "list" => Ok(DynamicMcpAction::List),
        [op, name] if op == "disconnect" && !name.trim().is_empty() => {
            Ok(DynamicMcpAction::Disconnect { name: name.clone() })
        }
        [op, executor, name, transport, values @ ..]
            if op == "connect" && !executor.trim().is_empty() && !name.trim().is_empty() =>
        {
            let endpoint = match (transport.as_str(), values) {
                ("stdio", [command, ..]) if !command.trim().is_empty() => {
                    DynamicMcpEndpoint::Stdio {
                        command: values.to_vec(),
                        workdir: None,
                    }
                }
                ("http", [url]) if !url.trim().is_empty() => {
                    DynamicMcpEndpoint::Http { url: url.clone() }
                }
                _ => return Err(USAGE),
            };
            Ok(DynamicMcpAction::Connect {
                executor: executor.clone(),
                name: name.clone(),
                endpoint,
            })
        }
        _ => Err(USAGE),
    }
}

impl ChatWidget {
    pub(super) fn dispatch_dynamic_mcp(&mut self) {
        let Some((args, _)) = self
            .bottom_pane
            .prepare_inline_args_submission(/*record_history*/ false)
        else {
            return;
        };
        self.bottom_pane.drain_pending_submission_state();
        let action = match parse_action(&args) {
            Ok(action) => action,
            Err(message) => {
                self.show_dynamic_mcp_message(message);
                return;
            }
        };
        let Some(thread_id) = self.thread_id() else {
            self.add_error_message("Start a session before using /mcp commands.".into());
            return;
        };
        self.app_event_tx
            .send(AppEvent::DynamicMcp { thread_id, action });
    }

    pub(crate) fn show_dynamic_mcp_message(&mut self, message: &str) {
        let lines = message
            .lines()
            .enumerate()
            .map(|(index, line)| {
                let prefix = if index == 0 { "• " } else { "  " };
                Line::from(vec![prefix.dim(), line.to_owned().into()])
            })
            .collect();
        self.add_plain_history_lines(lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn stdio_preserves_quoted_arguments_without_shell_expansion() {
        let DynamicMcpAction::Connect {
            executor,
            name,
            endpoint: DynamicMcpEndpoint::Stdio { command, workdir },
        } = parse_action(r#"connect e1 local stdio "my server" --root '/work dir' "" '$HOME'"#)
            .unwrap()
        else {
            panic!("expected stdio connection");
        };
        assert_eq!((executor.as_str(), name.as_str()), ("e1", "local"));
        assert_eq!(command, ["my server", "--root", "/work dir", "", "$HOME"]);
        assert_eq!(workdir, None);
    }

    #[test]
    fn http_accepts_one_url_and_disconnect_takes_the_name() {
        let DynamicMcpAction::Connect {
            executor,
            name,
            endpoint: DynamicMcpEndpoint::Http { url },
        } = parse_action("connect e2 remote http http://localhost:9000/mcp").unwrap()
        else {
            panic!("expected HTTP connection");
        };
        assert_eq!(
            (executor.as_str(), name.as_str(), url.as_str()),
            ("e2", "remote", "http://localhost:9000/mcp")
        );
        assert!(
            matches!(parse_action("disconnect remote"), Ok(DynamicMcpAction::Disconnect { name }) if name == "remote")
        );
    }

    #[test]
    fn invalid_commands_are_rejected_locally() {
        for args in [
            "list extra",
            "disconnect",
            "disconnect ''",
            "connect e1 name stdio",
            "connect e1 name http url extra",
            "connect e1 name stdio 'unclosed",
            "connect e1 name other command",
            "connect '' name stdio cmd",
        ] {
            assert!(parse_action(args).is_err(), "{args}");
        }
    }
}

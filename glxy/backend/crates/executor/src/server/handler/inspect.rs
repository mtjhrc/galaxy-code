use std::io;
use std::io::Read;

use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::inspect::Inspect;
use galaxy_code_executor_protocol::inspect::Matches;
use ignore::WalkBuilder;

use super::ExecServerHandler;
use crate::rpc::internal_error;

impl ExecServerHandler {
    pub(crate) async fn inspect(&self, params: Inspect) -> Result<Matches, JSONRPCErrorError> {
        self.process.require_initialized_for("inspect")?;
        tokio::task::spawn_blocking(move || inspect(params))
            .await
            .map_err(|err| internal_error(err.to_string()))?
            .map_err(|err| internal_error(err.to_string()))
    }
}

fn inspect(params: Inspect) -> io::Result<Matches> {
    let (path, query) = match params {
        Inspect::ListFiles { path } => (path, None),
        Inspect::Search { path, query } if !query.is_empty() => (path, Some(query)),
        Inspect::Search { .. } => {
            return Err(io::Error::other("expected a nonempty search string"));
        }
    };
    if !path.is_absolute() {
        return Err(io::Error::other("inspection root must be absolute"));
    }
    let mut result = Matches {
        lines: Vec::new(),
        truncated: false,
    };
    let mut remaining = 64 * 1024;
    let mut budget: u64 = 64 * 1024 * 1024;
    let walker = WalkBuilder::new(&path)
        .sort_by_file_path(std::path::Path::cmp)
        .build();
    'files: for (index, entry) in walker.enumerate() {
        if index >= 20_000 || budget == 0 {
            result.truncated = true;
            break;
        }
        let entry = entry.map_err(io::Error::other)?;
        if !entry.file_type().is_some_and(|ty| ty.is_file()) {
            continue;
        }
        let name = entry.path().display();
        let Some(query) = &query else {
            let item = name.to_string();
            if item.len() > remaining || result.lines.len() >= 500 {
                result.truncated = true;
                break;
            }
            remaining -= item.len();
            result.lines.push(item);
            continue;
        };
        let mut bytes = Vec::new();
        std::fs::File::open(entry.path())?
            .take(budget.min(1024 * 1024 + 1))
            .read_to_end(&mut bytes)?;
        budget -= bytes.len() as u64;
        if bytes.len() > 1024 * 1024 || budget == 0 {
            result.truncated = true;
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        for (line, value) in text.lines().enumerate() {
            if !value.contains(query) {
                continue;
            }
            let item = format!("{name}:{}:{value}", line + 1);
            if item.len() > remaining || result.lines.len() >= 500 {
                result.truncated = true;
                break 'files;
            }
            remaining -= item.len();
            result.lines.push(item);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn search_is_literal_and_skips_hidden_files() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().to_owned();
        let source = path.join("a");
        std::fs::write(&source, "aaaa\na.*\n")?;
        std::fs::write(path.join(".hidden"), "a.*")?;
        assert_eq!(
            inspect(Inspect::ListFiles { path: path.clone() })?,
            Matches {
                lines: vec![source.display().to_string()],
                truncated: false
            }
        );
        assert_eq!(
            inspect(Inspect::Search {
                path,
                query: "a.*".into()
            })?,
            Matches {
                lines: vec![format!("{}:2:a.*", source.display())],
                truncated: false
            }
        );
        Ok(())
    }
}

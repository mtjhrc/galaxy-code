#![cfg(unix)]

mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use anyhow::ensure;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::RemoteExecServerConnectArgs;
use galaxy_code_executor_protocol::ExecParams;
use galaxy_code_executor_protocol::ProcessId;
use galaxy_code_executor_protocol::ReadParams;
use galaxy_code_executor_protocol::editor::Draft;
use galaxy_code_executor_protocol::editor::EditorAction;
use galaxy_code_executor_protocol::editor::EditorInfo;
use pretty_assertions::assert_eq;

use common::exec_server::ExecServerHarness;
use common::exec_server::exec_server;

async fn connect(server: &ExecServerHarness) -> Result<ExecServerClient> {
    Ok(
        ExecServerClient::connect_websocket(RemoteExecServerConnectArgs::new(
            server.websocket_url().to_string(),
            "editor-test".to_string(),
        ))
        .await?,
    )
}

async fn start(client: &ExecServerClient, cwd: &Path, id: &str, script: &str) -> Result<ProcessId> {
    let process_id = ProcessId::from(id);
    client
        .exec(ExecParams {
            process_id: process_id.clone(),
            argv: vec!["/bin/sh".into(), "-ec".into(), script.into()],
            cwd: cwd.to_owned(),
            env: Default::default(),
            tty: false,
            editor: true,
            arg0: None,
        })
        .await?;
    Ok(process_id)
}

#[derive(Debug, PartialEq, Eq)]
enum Stop {
    Editor(EditorInfo),
    Exit(i32),
}

async fn next(client: &ExecServerClient, id: &ProcessId) -> Result<Stop> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut after_seq = None;
        loop {
            let response = client
                .read(ReadParams {
                    process_id: id.clone(),
                    after_seq,
                    max_bytes: None,
                    wait_ms: Some(200),
                })
                .await?;
            for chunk in response.chunks {
                eprint!("{}", String::from_utf8_lossy(&chunk.chunk.0));
                after_seq = Some(chunk.seq);
            }
            if let Some(editor) = response.editor {
                return Ok(Stop::Editor(editor));
            }
            if let Some(code) = response.exit_code {
                return Ok(Stop::Exit(code));
            }
        }
    })
    .await?
}

async fn pending(client: &ExecServerClient, id: &ProcessId) -> Result<EditorInfo> {
    match next(client, id).await? {
        Stop::Editor(editor) => Ok(editor),
        Stop::Exit(code) => anyhow::bail!("command exited with {code} before opening editor"),
    }
}

#[tokio::test]
async fn save_then_abort_reused_filename() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("message");
    fs::write(&file, "original")?;
    let id = start(
        &client,
        dir.path(),
        "twice",
        r#"
        "$VISUAL" message
        test "$(cat message)" = saved
        if "$EDITOR" message; then exit 2; else exit 3; fi
    "#,
    )
    .await?;
    let first = pending(&client, &id).await?;
    assert_eq!(first.original, file.canonicalize()?);
    assert_eq!(pending(&client, &id).await?, first);
    let initial = client.editor_read(&id, &first.path).await?;
    assert_eq!(
        initial,
        Draft {
            content: "original".into(),
            revision: 0
        }
    );
    client
        .editor_write(&id, &first.path, initial.revision, "saved".into())
        .await?;
    assert!(
        client
            .editor_write(&id, &first.path, initial.revision, "stale".into())
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&file)?, "original");
    fs::write(&file, "outside")?;
    assert!(
        client
            .editor_close(&id, &first.path, EditorAction::Save)
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&file)?, "outside");
    assert_eq!(
        client.editor_read(&id, &first.path).await?,
        Draft {
            content: "saved".into(),
            revision: 1
        }
    );
    fs::write(&file, "original")?;
    client
        .editor_close(&id, &first.path, EditorAction::Save)
        .await?;
    let second = pending(&client, &id).await?;
    assert_ne!(first.path, second.path);
    assert!(client.editor_read(&id, &first.path).await.is_err());
    client
        .editor_write(&id, &second.path, 0, "discard".into())
        .await?;
    client
        .editor_close(&id, &second.path, EditorAction::Abort)
        .await?;
    assert_eq!(next(&client, &id).await?, Stop::Exit(3));
    assert_eq!(fs::read_to_string(&file)?, "saved");
    Ok(())
}

#[tokio::test]
async fn editors_are_scoped_to_process_and_connection() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    let other = connect(&server).await?;
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("message"), "untouched")?;
    let script = r#"exec "$EDITOR" message"#;
    let a = start(&client, dir.path(), "one", script).await?;
    let b = start(&client, dir.path(), "two", script).await?;
    let first = pending(&client, &a).await?;
    let second = pending(&client, &b).await?;
    assert!(other.editor_read(&a, &first.path).await.is_err());
    assert!(client.editor_read(&b, &first.path).await.is_err());
    assert!(
        client
            .editor_write(&a, &first.path, 0, "binary\0".into())
            .await
            .is_err()
    );
    client.terminate(&a).await?;
    assert!(client.editor_read(&a, &first.path).await.is_err());
    client
        .editor_close(&b, &second.path, EditorAction::Save)
        .await?;
    assert_eq!(next(&client, &b).await?, Stop::Exit(0));
    Ok(())
}

#[tokio::test]
async fn reword_with_git_sequence_and_commit_editors() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    let dir = tempfile::tempdir()?;
    let id = start(
        &client,
        dir.path(),
        "rebase",
        r#"
        export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
        git init -q
        git config user.name Tester
        git config user.email test@example.com
        git commit -qm base --allow-empty
        echo change > file
        git add file
        git commit -qm original
        git rebase -i HEAD~1
        git log -1 --format=%s > result
    "#,
    )
    .await?;
    for (name, from, to) in [
        ("git-rebase-todo", "pick ", "reword "),
        ("COMMIT_EDITMSG", "original", "revised"),
    ] {
        let editor = pending(&client, &id).await?;
        ensure!(
            editor.path.starts_with("editor://") && editor.path.ends_with(name),
            "unexpected editor {editor:?}"
        );
        let draft = client.editor_read(&id, &editor.path).await?;
        ensure!(draft.content.contains(from), "missing {from} in {draft:?}");
        client
            .editor_write(
                &id,
                &editor.path,
                draft.revision,
                draft.content.replacen(from, to, 1),
            )
            .await?;
        client
            .editor_close(&id, &editor.path, EditorAction::Save)
            .await?;
    }
    assert_eq!(next(&client, &id).await?, Stop::Exit(0));
    assert_eq!(fs::read_to_string(dir.path().join("result"))?, "revised\n");
    Ok(())
}

#[tokio::test]
async fn rejects_unsupported_editor_invocations_and_honors_override() -> Result<()> {
    let server = exec_server().await?;
    let client = connect(&server).await?;
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("message"), "untouched")?;
    fs::write(dir.path().join("binary"), b"abc\0")?;
    fs::write(dir.path().join("large"), vec![b'x'; 1024 * 1024 + 1])?;
    std::os::unix::fs::symlink("message", dir.path().join("link"))?;
    let id = start(
        &client,
        dir.path(),
        "unsupported",
        r#"
        if "$EDITOR" message message; then exit 1; fi
        for file in link binary large .; do
            if "$EDITOR" "$file"; then exit 2; fi
        done
        EDITOR=/bin/true
        "$EDITOR" message
    "#,
    )
    .await?;
    assert_eq!(next(&client, &id).await?, Stop::Exit(0));
    assert_eq!(fs::read_to_string(dir.path().join("message"))?, "untouched");
    Ok(())
}

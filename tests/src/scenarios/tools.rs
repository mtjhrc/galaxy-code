//! Tool calls executed by a local executor.

use anyhow::Context;
use anyhow::Result;
use pretty_assertions::assert_eq;
use serde_json::json;

use crate::galaxy::Ctx;
use crate::galaxy::Executor;
use crate::galaxy::Galaxy;
use crate::llm::Provider;
use crate::llm::Reply;
use crate::llm::Script;

const SHELL: &str = "executor-tools__shell";
const WRITE: &str = "executor-tools__write";

fn shell_outputs(request: &crate::request::ModelRequest) -> Result<Vec<String>> {
    request
        .tool_results()
        .into_iter()
        .map(|text| {
            let result: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(result["state"], "exited");
            assert_eq!(result["exit_code"], 0);
            assert_eq!(result["truncated"], false);
            Ok(result["output"]
                .as_str()
                .context("missing shell output")?
                .to_owned())
        })
        .collect()
}

pub(super) async fn local_executor(glxy: &Galaxy) -> Result<String> {
    glxy.tui.submit("/mcp list").await?;
    glxy.tui.wait_for("Dynamic MCPs (0)").await?;
    let screen = glxy.tui.screen().await?;
    let (id, _) = screen
        .split_once("local (")
        .and_then(|(_, tail)| tail.split_once(')'))
        .context("missing live local executor ID")?;
    Ok(id.to_owned())
}

/// An approved shell command runs on the executor, and its output goes back
/// to the model.
pub async fn runs_shell(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let executor = local_executor(&glxy).await?;
    glxy.script(
        Script::new()
            .on_user(
                "compute the answer",
                Reply::tool_call(
                    SHELL,
                    json!({ "executor": executor, "command": "echo e2e-$((6 * 7))" }),
                ),
            )
            .on_tool_result(SHELL, Reply::text("the answer is 42")),
    )
    .await?;

    glxy.tui.submit("compute the answer").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("the answer is 42").await?;

    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    let results = requests[1].tool_results();
    assert_eq!(results.len(), 1);
    // Only the shell evaluates the arithmetic.
    assert!(
        results[0].contains("e2e-42"),
        "unexpected tool result: {results:?}"
    );
    glxy.shutdown().await
}

/// A declined shell command does not run, and the model is told so.
pub async fn declines_shell(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let executor = local_executor(&glxy).await?;
    let marker = glxy.workspace.join("declined");
    glxy.script(
        Script::new()
            .on_user(
                "touch the marker",
                Reply::tool_call(
                    SHELL,
                    json!({ "executor": executor, "command": format!("touch {}", marker.display()) }),
                ),
            )
            .on_tool_result(SHELL, Reply::text("understood, not touching it")),
    )
    .await?;

    glxy.tui.submit("touch the marker").await?;
    glxy.tui.wait_for("Yes, proceed (y)").await?;
    glxy.tui.press("Escape").await?;
    glxy.tui.wait_for("understood, not touching it").await?;

    assert!(
        !tokio::fs::try_exists(&marker).await?,
        "declined command ran"
    );
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].tool_results().len(), 1);
    glxy.shutdown().await
}

/// The write tool creates the file, and the transcript shows the change.
pub async fn writes_file(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let executor = local_executor(&glxy).await?;
    let path = glxy.workspace.join("notes.txt");
    glxy.script(
        Script::new()
            .on_user(
                "write the notes",
                Reply::tool_call(
                    WRITE,
                    json!({ "executor": executor, "path": path.display().to_string(), "content": "first line\nsecond line\n" }),
                ),
            )
            .on_tool_result(WRITE, Reply::text("notes written")),
    )
    .await?;

    glxy.tui.submit("write the notes").await?;
    // The prompt names the tool and its arguments instead of a command.
    glxy.tui
        .wait_for("Would you like to allow this tool call?")
        .await?;
    let screen = glxy.tui.screen().await?;
    let title = format!("Tool: write on \"local\" ({executor})");
    for expected in [title.as_str(), r#""content":"first line"#] {
        assert!(
            screen.contains(expected),
            "{expected:?} missing from\n{screen}"
        );
    }
    assert!(
        !screen.contains("$ "),
        "the prompt shows a command:\n{screen}"
    );
    glxy.approve().await?;
    glxy.tui.wait_for("notes written").await?;

    assert_eq!(
        tokio::fs::read_to_string(&path).await?,
        "first line\nsecond line\n"
    );
    insta::assert_snapshot!(
        "tools_writes_file",
        glxy.transcript().await?.replace(&executor, "[EXECUTOR]")
    );
    glxy.shutdown().await
}

/// Shell commands start in the session's working directory with the
/// executor's environment and no pager.
pub async fn shell_runs_in_workspace(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let executor = local_executor(&glxy).await?;
    let command = r#"pwd; echo "home=$HOME pager=$PAGER git_pager=$GIT_PAGER""#;
    glxy.script(
        Script::new()
            .on_user(
                "where am I",
                Reply::tool_call(SHELL, json!({ "executor": executor, "command": command })),
            )
            .on_tool_result(SHELL, Reply::text("located")),
    )
    .await?;

    glxy.tui.submit("where am I").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("located").await?;

    let requests = glxy.model_requests().await?;
    assert_eq!(
        shell_outputs(&requests[1])?,
        vec![format!(
            "{}\nhome={} pager=cat git_pager=cat\n",
            glxy.workspace.display(),
            glxy.home.display()
        )]
    );
    glxy.shutdown().await
}

/// `workdir` runs one command elsewhere without moving the working directory.
pub async fn shell_workdir(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let executor = local_executor(&glxy).await?;
    tokio::fs::create_dir(glxy.workspace.join("sub")).await?;
    glxy.script(
        Script::new()
            .on_user(
                "check both",
                Reply::tool_call(
                    SHELL,
                    json!({ "executor": executor, "command": "pwd", "workdir": "sub" }),
                ),
            )
            .on_tool_result(
                SHELL,
                Reply::tool_call(SHELL, json!({ "executor": executor, "command": "pwd" })),
            )
            .on_tool_result(SHELL, Reply::text("checked")),
    )
    .await?;

    glxy.tui.submit("check both").await?;
    glxy.approve().await?;
    glxy.approve().await?;
    glxy.tui.wait_for("checked").await?;

    let workspace = glxy.workspace.display();
    let requests = glxy.model_requests().await?;
    assert_eq!(
        shell_outputs(&requests[2])?,
        vec![format!("{workspace}/sub\n"), format!("{workspace}\n")]
    );
    glxy.shutdown().await
}

/// Individual tool switches preserve unrelated editing and background capabilities.
pub async fn tool_selection(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start_with_backend_config(
        ctx,
        provider,
        Executor::Local,
        "[tools]\nwrite = true\nconnect_executor = false\nconnect_mcp = true\n[models.'e2e-*'.tools]\nwrite = false\ncode = false\n",
    )
    .await?;
    let executor = local_executor(&glxy).await?;
    // Simulate a model replaying a tool call that is absent from the current catalog.
    glxy.script(
        Script::new()
            .on_user(
                "check tools",
                Reply::tool_call(
                    WRITE,
                    json!({"executor":executor,"path":"disabled.txt","content":"unexpected"}),
                ),
            )
            .on_tool_result(WRITE, Reply::text("tools checked")),
    )
    .await?;
    glxy.tui.submit("check tools").await?;
    glxy.tui.wait_for("tools checked").await?;
    let settings = tokio::fs::read_to_string(
        glxy.workspace
            .parent()
            .context("missing test directory")?
            .join("custom-backend.toml"),
    )
    .await?;
    assert!(settings.contains("connect_mcp = true"));
    assert!(!settings.contains("e2e-fake-key"));
    assert!(!tokio::fs::try_exists(glxy.workspace.join("disabled.txt")).await?);
    let requests = glxy.model_requests().await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].tool_results().len(), 1);
    let tools = requests.first().context("no model requests")?.tool_names();
    for name in [
        "apply_patch",
        "edit",
        "search",
        "shell",
        "process_read",
        "process_write",
        "process_stop",
        "cd",
    ] {
        assert!(
            tools.contains(&format!("executor-tools__{name}")),
            "missing {name}"
        );
    }
    for name in [
        WRITE,
        "executor-tools__code",
        "executor-tools__connect_executor",
        "executor-tools__connect_mcp",
    ] {
        assert!(!tools.iter().any(|tool| tool == name), "unexpected {name}");
    }
    glxy.shutdown().await
}

/// Live TUI changes affect the next model request in the same session.
pub async fn disconnect(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let executor = local_executor(&glxy).await?;
    glxy.tui.submit("/executors").await?;
    glxy.tui.wait_for("via server").await?;
    glxy.tui.submit("/disconnect local").await?;
    glxy.tui.wait_for("Disconnected executor 'local'.").await?;
    glxy.tui.submit("/executors").await?;
    glxy.tui.wait_for("No executors connected.").await?;
    let root = glxy.workspace.parent().context("missing test directory")?;
    insta::assert_snapshot!(
        "tools_disconnect",
        glxy.transcript()
            .await?
            .replace(&executor, "[EXECUTOR]")
            .replace(&root.display().to_string(), "[TEST]")
    );
    glxy.script(Script::new().on_user("check connection", Reply::text("disconnected now")))
        .await?;
    glxy.tui.submit("check connection").await?;
    glxy.tui.wait_for("disconnected now").await?;
    let requests = glxy.model_requests().await?;
    let tools = requests.first().context("no model requests")?.tool_names();
    assert!(
        tools
            .iter()
            .any(|name| name == "executor-tools__connect_executor")
    );
    assert!(!tools.iter().any(|name| name == SHELL || name == WRITE));
    glxy.shutdown().await
}

/// Only an explicit selection can grant a model attachment unrestricted access.
pub async fn connect_policy(ctx: Ctx, provider: Provider) -> Result<()> {
    const CONNECT: &str = "executor-tools__connect_executor";
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let parent = local_executor(&glxy).await?;
    let dir = glxy.workspace.parent().context("missing test directory")?;
    let socket = dir.join("run/executor.sock");
    glxy.script(Script::new().on_user("attach guest", Reply::tool_call(CONNECT,
        json!({"via":parent, "name":"guest", "uri":format!("unix://{}",socket.display()), "root":glxy.workspace})))
        .on_tool_result(CONNECT, Reply::text("guest attached"))).await?;
    glxy.tui.submit("attach guest").await?;
    glxy.tui
        .wait_for("Connect and allow all operations")
        .await?;
    let screen = glxy.tui.screen().await?;
    let screen = &screen[screen
        .find("Connect this executor?")
        .context("missing prompt")?..];
    insta::assert_snapshot!(
        "tools_connect_policy",
        screen
            .replace(&parent, "[PARENT]")
            .replace(&dir.display().to_string(), "[TEST]")
    );
    glxy.tui.press("Down").await?;
    glxy.tui.press("Enter").await?;
    glxy.tui.wait_for("guest attached").await?;
    let requests = glxy.model_requests().await?;
    let result: serde_json::Value = serde_json::from_str(&requests[1].tool_results()[0])?;
    assert_eq!(result["permission"], "allow");
    glxy.shutdown().await
}

pub async fn ssh(ctx: Ctx, provider: Provider) -> Result<()> {
    let mut glxy = Galaxy::start(ctx, provider, Executor::Ssh).await?;
    glxy.tui.submit("/connect --ssh alice@lab").await?;
    glxy.tui.wait_for("SSH test password:").await?;
    glxy.tui.type_text("only-at-terminal").await?;
    glxy.tui.press("Enter").await?;
    glxy.tui
        .wait_for("Connected executor 'alice@lab' over SSH")
        .await?;
    let screen = glxy.tui.screen().await?;
    assert!(!screen.contains("only-at-terminal"));
    let message = screen
        .lines()
        .find(|line| line.contains("Connected executor 'alice@lab'"))
        .context("missing SSH confirmation")?;
    insta::assert_snapshot!("tools_ssh", message);
    assert!(glxy.model_requests().await?.is_empty());
    glxy.tui.submit("/mcp list").await?;
    glxy.tui.wait_for("Dynamic MCPs (0)").await?;
    let screen = glxy.tui.screen().await?;
    let (executor, _) = screen
        .split_once("alice@lab (")
        .and_then(|(_, tail)| tail.split_once(')'))
        .context("missing remote ID")?;
    glxy.script(
        Script::new()
            .on_user(
                "check remote",
                Reply::tool_call(
                    SHELL,
                    json!({"executor": executor, "command":"printf remote-ok"}),
                ),
            )
            .on_tool_result(SHELL, Reply::text("remote verified")),
    )
    .await?;
    glxy.tui.submit("check remote").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("remote verified").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(shell_outputs(&requests[1])?, vec!["remote-ok"]);
    assert!(
        requests
            .iter()
            .all(|r| !r.body.to_string().contains("only-at-terminal"))
    );
    glxy.replace_tui().await?;
    glxy.tui.submit("/resume").await?;
    glxy.tui.wait_for(crate::llm::TITLE).await?;
    glxy.tui.press("Down").await?;
    glxy.tui.press("Enter").await?;
    glxy.tui.wait_for("remote verified").await?;
    glxy.tui.submit("/mcp list").await?;
    glxy.tui.wait_for(executor).await?;
    glxy.tui.submit("/disconnect alice@lab").await?;
    glxy.tui
        .wait_for("Disconnected executor 'alice@lab'.")
        .await?;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let entries = std::fs::read_dir(&glxy.home)?.collect::<std::io::Result<Vec<_>>>()?;
            if !entries.iter().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".glxy-ssh.")
            }) {
                return Ok::<(), std::io::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .context("SSH deployment still present after disconnect")??;
    glxy.shutdown().await
}

/// Multiple managed processes coexist with external executors.
pub async fn managed(ctx: Ctx, provider: Provider) -> Result<()> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let dir = glxy.workspace.parent().context("missing test directory")?;
    let path = &glxy.workspace;
    for name in ["idle", "active"] {
        glxy.tui
            .submit(&format!("/connect --here --name {name} {}", path.display()))
            .await?;
        glxy.tui
            .wait_for(&format!("Connected executor '{name}'."))
            .await?;
    }
    glxy.tui.submit("/executors").await?;
    glxy.tui.wait_for("active (").await?;
    let screen = glxy.tui.screen().await?;
    let (active, _) = screen
        .split_once("active (")
        .and_then(|(_, tail)| tail.split_once(')'))
        .context("missing managed executor")?;

    assert_eq!(screen.matches("via server").count(), 3);
    let list = screen
        .lines()
        .filter(|s| s.contains(" via "))
        .map(|line| {
            let (name, rest) = line.split_once('(').context("missing name")?;
            let (_, uri) = rest.split_once(')').context("missing executor id")?;
            Ok(format!("{name}([ID]){uri}").replace(&dir.display().to_string(), "[TEST]"))
        })
        .collect::<Result<Vec<_>>>()?;
    insta::assert_snapshot!("tools_managed", list.join("\n"));
    glxy.tui.submit("/disconnect idle").await?;
    glxy.tui.wait_for("Disconnected executor 'idle'.").await?;
    glxy.script(
        Script::new()
            .on_user(
                "check active",
                Reply::tool_call(
                    SHELL,
                    json!({"executor": active, "command":"printf managed"}),
                ),
            )
            .on_tool_result(SHELL, Reply::text("active verified")),
    )
    .await?;
    glxy.tui.submit("check active").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("active verified").await?;
    let requests = glxy.model_requests().await?;
    assert_eq!(shell_outputs(&requests[1])?, vec!["managed"]);
    glxy.shutdown().await
}

const TRANSFER: &str = "executor-tools__transfer";

async fn transfer_pair(ctx: Ctx, provider: Provider) -> Result<(Galaxy, String, String)> {
    let glxy = Galaxy::start(ctx, provider, Executor::Local).await?;
    let dir = glxy.workspace.parent().context("missing test directory")?;
    let socket = dir.join("run/executor.sock");
    glxy.tui
        .submit(&format!("/connect other unix://{}", socket.display()))
        .await?;
    glxy.tui.wait_for("Connected executor 'other'.").await?;
    let first = local_executor(&glxy).await?;
    let screen = glxy.tui.screen().await?;
    let (other, _) = screen
        .split_once("other (")
        .and_then(|(_, tail)| tail.split_once(')'))
        .context("missing second executor")?;
    Ok((glxy, first, other.into()))
}

pub async fn transfer(ctx: Ctx, provider: Provider) -> Result<()> {
    const CD: &str = "executor-tools__cd";
    let (glxy, first, other) = transfer_pair(ctx, provider).await?;
    let src = glxy.workspace.join("source");
    let dst = glxy.workspace.join("other folder");
    tokio::fs::create_dir(&src).await?;
    tokio::fs::create_dir(&dst).await?;
    let data = (0..=255u8).cycle().take(105123).collect::<Vec<_>>();
    tokio::fs::write(src.join("payload"), &data).await?;
    glxy.tui.submit("/cd other other folder").await?;
    glxy.tui.wait_for("Working directory for 'other'").await?;
    insta::assert_snapshot!(
        "executor_cd",
        glxy.transcript()
            .await?
            .replace(&first, "[FIRST]")
            .replace(&other, "[OTHER]")
    );
    glxy.script(Script::new().on_user("move bytes",Reply::tool_call(CD,json!({"executor":first,"path":"source"})))
        .on_tool_result(CD,Reply::tool_call(TRANSFER,json!({"from_executor":first,"to_executor":other,"source":{"path":"payload"},"destination":{"path":"received"}})))
        .on_tool_result(TRANSFER,Reply::text("transfer complete"))).await?;
    glxy.tui.submit("move bytes").await?;
    glxy.tui.wait_for("Tool: cd on").await?;
    glxy.tui.press("y").await?;
    glxy.tui.wait_for("Transfer from").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("transfer complete").await?;
    assert_eq!(tokio::fs::read(dst.join("received")).await?, data);
    let requests = glxy.model_requests().await?;
    let result: serde_json::Value = serde_json::from_str(
        &requests
            .last()
            .context("no request")?
            .tool_results()
            .last()
            .context("no result")?,
    )?;
    assert_eq!(
        result,
        json!({"bytes":105123,"output":"","truncated":false})
    );
    glxy.shutdown().await
}

pub async fn pipe(ctx: Ctx, provider: Provider) -> Result<()> {
    let (glxy, first, other) = transfer_pair(ctx, provider).await?;
    glxy.script(Script::new().on_user("pipe bytes", Reply::tool_call(TRANSFER,json!({"from_executor":other,"to_executor":first,"source":{"command":"head -c 100000 /dev/zero"},"destination":{"command":"wc -c"}})))
        .on_tool_result(TRANSFER,Reply::text("pipe complete"))).await?;
    glxy.tui.submit("pipe bytes").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("pipe complete").await?;
    let requests = glxy.model_requests().await?;
    let result: serde_json::Value = serde_json::from_str(&requests[1].tool_results()[0])?;
    assert_eq!(
        result,
        json!({"bytes":100000,"output":"100000\n","truncated":false})
    );
    glxy.shutdown().await
}

pub async fn deny_transfer(ctx: Ctx, provider: Provider) -> Result<()> {
    let (glxy, first, other) = transfer_pair(ctx, provider).await?;
    glxy.script(Script::new().on_user("decline this", Reply::tool_call(TRANSFER,json!({"from_executor":first,"to_executor":other,"source":{"command":"touch producer"},"destination":{"command":"touch consumer"}})))
        .on_tool_result(TRANSFER,Reply::text("transfer denied"))).await?;
    glxy.tui.submit("decline this").await?;
    glxy.tui.wait_for("Transfer from").await?;
    glxy.tui.press("Escape").await?;
    glxy.tui.wait_for("transfer denied").await?;
    for name in ["producer", "consumer"] {
        assert!(!tokio::fs::try_exists(glxy.workspace.join(name)).await?);
    }
    glxy.shutdown().await
}

pub async fn failed_transfer(ctx: Ctx, provider: Provider) -> Result<()> {
    let (glxy, first, other) = transfer_pair(ctx, provider).await?;
    let target = glxy.workspace.join("original");
    tokio::fs::write(&target, b"keep me").await?;
    glxy.script(Script::new().on_user("failed producer", Reply::tool_call(TRANSFER,json!({"from_executor":first,"to_executor":other,"source":{"command":"printf partial; exit 7"},"destination":{"path":"original"},"overwrite":true})))
        .on_tool_result(TRANSFER,Reply::text("failure noted"))).await?;
    glxy.tui.submit("failed producer").await?;
    glxy.approve().await?;
    glxy.tui.wait_for("failure noted").await?;
    let requests = glxy.model_requests().await?;
    assert!(requests[1].tool_results()[0].contains("exit status: 7"));
    assert_eq!(tokio::fs::read(&target).await?, b"keep me");
    glxy.shutdown().await
}

/// A command approved on the first device finishes after that UI exits.
pub async fn handoff(ctx: Ctx, provider: Provider) -> Result<()> {
    let mut glxy = Galaxy::start(ctx, provider, Executor::None).await?;
    glxy.tui
        .submit(&format!("/connect --here {}", glxy.workspace.display()))
        .await?;
    glxy.tui.wait_for("Connected executor 'local'.").await?;
    let executor = local_executor(&glxy).await?;
    let task = "finish after detach";
    glxy.script(Script::new().on_user(task,Reply::tool_call(SHELL,json!({
        "executor":executor,
        "command":"touch running; while [ ! -e release ]; do sleep 0.05; done; printf handoff-ok"
    }))).on_tool_result(SHELL,Reply::text("finished on the server"))).await?;
    glxy.tui.submit(task).await?;
    glxy.approve().await?;
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !glxy.workspace.join("running").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await?;
    glxy.replace_tui().await?;
    tokio::fs::write(glxy.workspace.join("release"), b"").await?;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let requests = glxy.model_requests().await?;
            if requests.len() == 2 {
                assert_eq!(shell_outputs(&requests[1])?, vec!["handoff-ok"]);
                return Ok::<(), anyhow::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await??;
    glxy.tui.submit("/resume").await?;
    glxy.tui.wait_for(crate::llm::TITLE).await?;
    glxy.tui.press("Down").await?;
    glxy.tui.press("Enter").await?;
    glxy.tui.wait_for("finished on the server").await?;
    assert_eq!(local_executor(&glxy).await?, executor);
    glxy.shutdown().await
}

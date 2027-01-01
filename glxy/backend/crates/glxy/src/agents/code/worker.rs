//! Run Monty in a fresh copy of the Galaxy executable. The worker has no
//! session state. Its JSON requests are untrusted input to the agent loop.
use super::CallOutcome;
use super::Event;
use super::Invocation;
use super::MAX_BYTES;
use super::MAX_CALLS;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use monty::MontyRun;
use monty::RunProgress;
use monty_types::CompileOptions;
use monty_types::DateTimeSource;
use monty_types::ExcType;
use monty_types::ExtFunctionResult;
use monty_types::MontyException;
use monty_types::MontyObject;
use monty_types::OsFunctionCall;
use monty_types::OsPolicy;
use monty_types::PrintWriter;
use monty_types::ResourceLimits;
use monty_types::ResourceTracker;
use monty_types::SleepMode;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::BufRead;
use std::io::Write;
use std::time::Duration;
use std::time::Instant;

pub const WORKER_ARG: &str = "--monty-worker";

const HELPERS: &str = include_str!("helpers.py");

pub fn run_worker() -> Result<()> {
    #[cfg(unix)]
    {
        use rlimit::Resource;
        // Bound the entire process, including compilation and output rendering.
        for (resource, cap) in [
            (Resource::AS, 512 << 20),
            (Resource::CPU, 5),
            (Resource::CORE, 0),
        ] {
            let (soft, hard) = resource.get()?;
            resource.set(soft.min(cap), hard.min(cap))?;
        }
    }
    let mut input = std::io::stdin().lock().lines();
    let mut output = std::io::stdout().lock();
    let mut send = |event: Event| -> Result<()> {
        serde_json::to_writer(&mut output, &event)?;
        output.write_all(b"\n")?;
        output.flush()?;
        Ok(())
    };
    let result = execute(&mut input, &mut send);
    send(match result {
        Ok(text) => Event::Done(text),
        Err(error) => Event::Error(script_error(&error)),
    })
}

fn script_error(error: &anyhow::Error) -> String {
    let mut text = format!("{error:#}");
    if let Some(exc) = error.downcast_ref::<MontyException>() {
        match (exc.exc_type(), exc.message()) {
            (ExcType::AttributeError, Some(msg)) if msg.contains("'MCP'") => {
                text.push_str("\nInspect dir(server) for available methods and server.schemas for arguments. Use tools(name) to refresh discovery.");
            }
            (ExcType::TypeError, Some(msg))
                if msg.contains("list")
                    && msg.contains("await")
                    && exc
                        .traceback()
                        .last()
                        .and_then(|frame| frame.preview_line.as_deref())
                        .is_some_and(|line| line.contains("tools(")) =>
            {
                text.push_str("\ntools(query) is synchronous and returns a list. Remove await.");
            }
            _ => {}
        }
    }
    text
}

fn execute(
    input: &mut impl Iterator<Item = std::io::Result<String>>,
    send: &mut impl FnMut(Event) -> Result<()>,
) -> Result<String> {
    let source: String = serde_json::from_str(&input.next().context("missing source")??)?;
    let runner = MontyRun::new(
        format!("{HELPERS}\n{source}"),
        "code.py",
        vec![],
        CompileOptions::default(),
    )?
    .with_os_policy(OsPolicy {
        datetime: DateTimeSource::System,
        sleep: SleepMode::CallHost,
        ..OsPolicy::default()
    });
    let limits = ResourceLimits::default()
        .max_feed_duration(Duration::from_secs(3))
        .max_recursion_depth(128);
    let mut output = String::new();
    let mut printed = 0;
    let mut timers = BTreeMap::new();
    let mut pending = BTreeMap::<u32, Invocation>::new();
    let mut progress = runner.start(
        vec![],
        ResourceTracker::new(limits),
        PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
    )?;
    loop {
        match progress {
            RunProgress::Complete(value) => {
                // Monty represents an unconsumed coroutine as a repr. Do not
                // print the helper itself when a bare notification ends a cell.
                if value != MontyObject::repr("<coroutine object _answer>")
                    && (value != MontyObject::none() || output.len() == printed)
                {
                    output.push_str(&value.to_string());
                }
                ensure!(output.len() <= MAX_BYTES, "code output too large");
                return Ok(output.split_off(printed));
            }
            RunProgress::FunctionCall(call) => {
                ensure!(
                    call.args.args().len() == 1 && call.args.kwargs().len() == 0,
                    "Unknown function {}. Use tools(), await call() or await yield_to_model()",
                    call.function_name
                );
                let payload = call
                    .args
                    .arg(0)
                    .and_then(|arg| arg.as_str())
                    .context("expected string argument")?;
                ensure!(payload.len() <= MAX_BYTES, "tool request too large");
                match call.function_name.as_str() {
                    "_call" => {
                        ensure!(pending.len() < MAX_CALLS, "Too many concurrent calls");
                        pending.insert(call.call_id, serde_json::from_str(payload)?);
                        progress = call.resume_pending(PrintWriter::CollectString(&mut output, Some(MAX_BYTES)))?;
                        continue;
                    }
                    "_tools" => send(Event::List(payload.to_owned()))?,
                    "_post_to_model" => {
                        let data: Value = serde_json::from_str(payload)?;
                        let chunk = output[printed..].to_owned();
                        printed = output.len();
                        // A direct await enters _answer before any other host interaction.
                        // Coalesce that pair into one question. Otherwise deliver the
                        // notification and let the Python coroutine be awaited later.
                        let ticket = serde_json::to_string(&(call.call_id, &data))?;
                        let next = call.resume(MontyObject::string(ticket.clone()),
                            PrintWriter::CollectString(&mut output, Some(MAX_BYTES)));
                        progress = match next {
                            Ok(RunProgress::FunctionCall(wait)) if wait.function_name == "_wait_for_model"
                                && wait.args.arg(0).and_then(|v| v.as_str()) == Some(ticket.as_str()) => {
                                send(Event::Yield { data, output: chunk })?;
                                let reply = input.next().context("session closed")??;
                                wait.resume(MontyObject::string(reply),
                                    PrintWriter::CollectString(&mut output, Some(MAX_BYTES)))?
                            }
                            other => {
                                send(Event::Notify { data, output: chunk })?;
                                input.next().context("session closed")??;
                                other?
                            }
                        };
                        continue;
                    }
                    "_wait_for_model" => {
                        let (_, data): (u32, Value) = serde_json::from_str(payload)?;
                        send(Event::Yield { data, output: output[printed..].to_owned() })?;
                        printed = output.len();
                    }
                    name => bail!("Unknown function {name}. Use tools(), await call() or await yield_to_model()"),
                }
                let response = input.next().context("session closed")??;
                progress = call.resume(
                    MontyObject::string(response),
                    PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
                )?;
            }
            RunProgress::NameLookup(lookup) => bail!("Unknown name {}. Each new code script starts fresh. Reopen handles with await get_executor(name) or await get_mcp(name).", lookup.name),
            RunProgress::OsCall(call) => {
                let OsFunctionCall::AsyncSleep(delay) = call.function_call else {
                    bail!("OS access is disabled. Use call() for executor tools.")
                };
                ensure!(delay <= Duration::from_secs(3600), "sleep exceeds one hour");
                ensure!(timers.len() < MAX_CALLS, "Too many concurrent sleeps");
                timers.insert(call.call_id, Instant::now() + delay);
                let result = ExtFunctionResult::Future(call.call_id);
                progress = call.resume(
                    result,
                    PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
                )?;
            }
            RunProgress::ResolveFutures(waiting) => {
                // Monty reports a set of blocked futures in arbitrary order.
                // Present simultaneous requests in creation order for approvals.
                let mut ids = waiting.pending_call_ids().to_vec();
                ids.sort_unstable();
                let next_timer = ids
                    .iter()
                    .filter_map(|id| timers.get(id).map(|time| (*time, *id)))
                    .min();
                ids.retain(|id| !timers.contains_key(id));
                if ids.is_empty() {
                    let (deadline, id) = next_timer.context("Missing timer")?;
                    timers.remove(&id);
                    send(Event::Sleep(
                        deadline.saturating_duration_since(Instant::now()),
                    ))?;
                    input.next().context("session closed")??;
                    progress = waiting.resume(
                        vec![(id, ExtFunctionResult::Return(MontyObject::none()))],
                        PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
                    )?;
                    continue;
                }
                let batch = ids
                    .iter()
                    .map(|id| pending.remove(id).context("Unknown pending call"))
                    .collect::<Result<Vec<_>>>()?;
                send(Event::Calls(batch))?;
                let outcomes: Vec<CallOutcome> =
                    serde_json::from_str(&input.next().context("session closed")??)?;
                ensure!(outcomes.len() == ids.len(), "Mismatched tool results");
                let results = ids
                    .iter()
                    .copied()
                    .zip(outcomes)
                    .map(|(id, outcome)| {
                        let result = match outcome {
                            CallOutcome::Value(value) => {
                                ExtFunctionResult::Return(MontyObject::string(value.to_string()))
                            }
                            CallOutcome::Error(error) => ExtFunctionResult::Error(
                                MontyException::new(ExcType::RuntimeError, Some(error)),
                            ),
                        };
                        (id, result)
                    })
                    .collect();
                progress = waiting.resume(
                    results,
                    PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
                )?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn evaluate(code: &str) -> Result<String> {
        let mut lines = std::iter::once(Ok(serde_json::to_string(code)?));
        execute(&mut lines, &mut |_| bail!("unexpected host call"))
    }

    #[test]
    fn arithmetic_prints_and_fresh_globals() {
        assert_eq!(
            evaluate("import math\nx = 3\nprint(x)\nmath.sqrt(x**2 + 16)").unwrap(),
            "3\n5.0"
        );
        assert!(evaluate("x")
            .unwrap_err()
            .to_string()
            .contains("Unknown name x. Each new code script starts fresh"));
    }

    #[test]
    fn executor_methods_bind_ids_and_preserve_arguments_in_parallel() {
        let code = r#"import asyncio
machine = await get_executor("machine1")
other = await get_executor("e2")
await asyncio.gather(machine.read_file("data", line=2), other.shell("pwd", yield_ms=0))"#;
        let inventory =
            r#"[{"value":[{"name":"machine1","executor":"e1"},{"name":"guest","executor":"e2"}]}]"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok(inventory.into()),
            Ok(inventory.into()),
            Ok(r#"[{"value":"text"},{"value":"output"}]"#.into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        let lookup = serde_json::json!({"Calls":[{"name":"list_executors","arguments":{}}]});
        assert_eq!(
            sent,
            [
                lookup.clone(),
                lookup,
                serde_json::json!({"Calls":[
                    {"name":"read","arguments":{"executor":"e1","path":"data","line":2}},
                    {"name":"shell","arguments":{"executor":"e2","command":"pwd","yield_ms":0}}
                ]})
            ]
        );
    }

    #[test]
    fn missing_or_ambiguous_executor_never_dispatches_a_file_call() {
        for (inventory, expected) in [
            (r#"[{"value":[]}]"#, "Unknown executor"),
            (
                r#"[{"value":[{"name":"host","executor":"e1"},{"name":"e1","executor":"e2"}]}]"#,
                "Ambiguous executor",
            ),
        ] {
            let code = "machine = await get_executor('e1')\nawait machine.read_file('x')";
            let mut lines = [
                Ok(serde_json::to_string(code).unwrap()),
                Ok(inventory.into()),
            ]
            .into_iter();
            let error = execute(&mut lines, &mut |_| Ok(())).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn discovery_errors_explain_how_to_inspect_tools() {
        for (code, hint) in [
            ("await tools('wtl')", "Remove await"),
            (
                "server = MCP({'name':'wtl'}, 'attached')\nawait server.read_repo()",
                "dir(server)",
            ),
        ] {
            let mut lines = [Ok(serde_json::to_string(code).unwrap()), Ok("[]".into())].into_iter();
            let error = execute(&mut lines, &mut |_| Ok(())).unwrap_err();
            let message = script_error(&error);
            assert!(message.contains(hint), "{message}");
        }
    }

    #[test]
    fn http_attachment_exposes_only_its_own_methods_and_preserves_argument_names() {
        let code = r#"machine = await get_executor("e1")
git = await machine.attach_mcp("git", url="https://example.test/mcp")
assert not hasattr(git, "other")
assert [n for n in dir(git) if n.startswith("read")] == ["read_repo"]
assert git.schemas["read_repo"]["name"] == "mcp_git__read_repo"
await git.read_repo(name="project")
await git.call("detach", name="file")
await git.detach()"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok(r#"[{"value":[{"name":"host","executor":"e1"}]}]"#.into()),
            Ok(r#"[{"value":{"name":"git","executor":"e1","tool_count":2}}]"#.into()),
            Ok(r#"[{"name":"mcp_git__read_repo"},{"name":"mcp_git__detach"},{"name":"mcp_else__other"}]"#.into()),
            Ok(r#"[{"value":null}]"#.into()),
            Ok(r#"[{"value":null}]"#.into()),
            Ok(r#"[{"value":null}]"#.into()),
        ].into_iter();
        let mut sent = Vec::new();
        execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            serde_json::Value::Array(sent),
            serde_json::json!([
                {"Calls":[{"name":"list_executors","arguments":{}}]},
                {"Calls":[{"name":"connect_mcp","arguments":{"executor":"e1","name":"git","transport":"http","url":"https://example.test/mcp"}}]},
                {"List":"mcp_git__"},
                {"Calls":[{"name":"mcp_git__read_repo","arguments":{"name":"project"}}]},
                {"Calls":[{"name":"mcp_git__detach","arguments":{"name":"file"}}]},
                {"Calls":[{"name":"disconnect_mcp","arguments":{"name":"git"}}]}
            ])
        );
    }

    #[test]
    fn gather_submits_one_batch_and_resumes_in_argument_order() {
        let code = r#"import asyncio
a, b = await asyncio.gather(call("left", n=1), call("right", n=2))
[a,b]"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok(r#"[{"value":11},{"value":22}]"#.into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            sent,
            [serde_json::json!({"Calls":[
                {"name":"left","arguments":{"n":1}},
                {"name":"right","arguments":{"n":2}}
            ]})]
        );
        assert_eq!(result, "[11, 22]");
    }

    #[test]
    fn tool_errors_are_catchable_python_exceptions() {
        let code = r#"try:
    await call("broken")
except RuntimeError as error:
    print(f"caught: {error}")
else:
    print("not caught")"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok(r#"[{"error":"tool exploded"}]"#.into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            sent,
            [serde_json::json!({"Calls":[
                {"name":"broken","arguments":{}}
            ]})]
        );
        assert_eq!(result, "caught: tool exploded\n");
    }

    #[test]
    fn bare_notification_can_end_a_script() {
        let mut lines = [
            Ok(serde_json::to_string("yield_to_model('done')").unwrap()),
            Ok("null".into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            sent,
            [serde_json::json!({"Notify":{"data":"done","output":""}})]
        );
        assert_eq!(result, "");
    }

    #[test]
    fn delayed_await_still_requires_a_real_reply() {
        let code = r#"reply = yield_to_model("ready?")
tools()
await reply"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok("null".into()),
            Ok("[]".into()),
            Ok("7".into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            sent,
            [
                serde_json::json!({"Notify":{"data":"ready?","output":""}}),
                serde_json::json!({"List":""}),
                serde_json::json!({"Yield":{"data":"ready?","output":""}}),
            ]
        );
        assert_eq!(result, "7");
    }

    #[test]
    fn concurrent_timers_preserve_gather_order_and_results() {
        let code = r#"import asyncio
await asyncio.gather(asyncio.sleep(8, "last"), asyncio.sleep(1, "first"))"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok("null".into()),
            Ok("null".into()),
        ]
        .into_iter();
        let mut delays = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            let Event::Sleep(delay) = event else {
                bail!("expected a timer")
            };
            delays.push(delay);
            Ok(())
        })
        .unwrap();
        assert_eq!(delays.len(), 2);
        assert!(delays[0] <= Duration::from_secs(1) && delays[1] > Duration::from_secs(1));
        assert_eq!(result, "['last', 'first']");
    }

    #[test]
    fn notification_then_sleep_then_question() {
        let code = r#"import asyncio
print("starting")
yield_to_model("started")
answer = await asyncio.sleep(30, result=42)
reply = await yield_to_model(answer)
reply["retry"]"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok("null".into()),
            Ok("null".into()),
            Ok(r#"{"retry":true}"#.into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            sent[0],
            serde_json::json!({"Notify":{"data":"started","output":"starting\n"}})
        );
        assert!(sent[1]["Sleep"]["secs"].as_u64().unwrap() >= 29);
        assert_eq!(
            sent[2],
            serde_json::json!({"Yield":{"data":42,"output":""}})
        );
        assert_eq!(result, "True");
    }

    #[test]
    fn yield_preserves_loop_and_emits_only_new_output() {
        let code = r#"answers = []
for i in range(2):
    print(i)
    answers.append(await yield_to_model(i))
answers"#;
        let mut lines = [
            Ok(serde_json::to_string(code).unwrap()),
            Ok("null".into()),
            Ok("false".into()),
        ]
        .into_iter();
        let mut sent = Vec::new();
        let result = execute(&mut lines, &mut |event| {
            sent.push(serde_json::to_value(event)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            sent,
            [
                serde_json::json!({"Yield":{"data":0,"output":"0\n"}}),
                serde_json::json!({"Yield":{"data":1,"output":"1\n"}})
            ]
        );
        assert_eq!(result, "[None, False]");
    }

    #[test]
    fn refuses_os_access_and_excess_output() {
        for code in ["open('/etc/hosts').read()", "import os\nos.getenv('HOME')"] {
            assert!(evaluate(code)
                .unwrap_err()
                .to_string()
                .contains("OS access is disabled"));
        }
        assert!(evaluate("print('x' * 65537)").is_err());
        assert!(evaluate("'x' * 65537").is_err());
    }
}

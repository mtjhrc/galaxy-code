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
use monty_types::OsPolicy;
use monty_types::PrintWriter;
use monty_types::ResourceLimits;
use monty_types::ResourceTracker;
use std::collections::BTreeMap;
use std::io::BufRead;
use std::io::Write;
use std::time::Duration;

pub const WORKER_ARG: &str = "--monty-worker";

const HELPERS: &str = r#"import json as _json
def tools(query=""):
    return _json.loads(_tools(query))

async def call(name, arguments=None, **kwargs):
    if arguments is not None and kwargs:
        raise TypeError("Pass a dictionary or keyword arguments")
    payload = {"name": name, "arguments": kwargs if arguments is None else arguments}
    return _json.loads(await _call(_json.dumps(payload)))

async def yield_to_model(data):
    return _json.loads(_yield(_json.dumps(data)))

"#;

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
        Err(error) => Event::Error(format!("{error:#}")),
    })
}

fn execute(
    input: &mut impl Iterator<Item = std::io::Result<String>>,
    send: &mut impl FnMut(Event) -> Result<()>,
) -> Result<String> {
    let source: String = serde_json::from_str(&input.next().context("missing source")??)?;
    let runner = MontyRun::new(
        format!("{HELPERS}{source}"),
        "code.py",
        vec![],
        CompileOptions::default(),
    )?
    .with_os_policy(OsPolicy {
        datetime: DateTimeSource::System,
        ..OsPolicy::default()
    });
    let limits = ResourceLimits::default()
        .max_feed_duration(Duration::from_secs(3))
        .max_recursion_depth(128);
    let mut output = String::new();
    let mut printed = 0;
    let mut pending = BTreeMap::<u32, Invocation>::new();
    let mut progress = runner.start(
        vec![],
        ResourceTracker::new(limits),
        PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
    )?;
    loop {
        match progress {
            RunProgress::Complete(value) => {
                if value != MontyObject::none() || output.len() == printed {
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
                    "_yield" => {
                        send(Event::Yield {
                            data: serde_json::from_str(payload)?,
                            output: output[printed..].to_owned(),
                        })?;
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
            RunProgress::NameLookup(lookup) => bail!("Unknown name {}", lookup.name),
            RunProgress::OsCall(_) => {
                bail!("OS access is disabled. Use call() for executor tools.")
            }
            RunProgress::ResolveFutures(waiting) => {
                // Monty reports a set of blocked futures in arbitrary order.
                // Present simultaneous requests in creation order for approvals.
                let mut ids = waiting.pending_call_ids().to_vec();
                ids.sort_unstable();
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
            .contains("Unknown name"));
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

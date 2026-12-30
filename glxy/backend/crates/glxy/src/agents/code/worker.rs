//! Run Monty in a fresh copy of the Galaxy executable. The worker has no
//! session state. Its JSON requests are untrusted input to the agent loop.
use super::Event;
use super::MAX_BYTES;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use monty::MontyRun;
use monty::RunProgress;
use monty_types::CompileOptions;
use monty_types::MontyObject;
use monty_types::PrintWriter;
use monty_types::ResourceLimits;
use monty_types::ResourceTracker;
use std::io::BufRead;
use std::io::Write;
use std::time::Duration;

pub const WORKER_ARG: &str = "--monty-worker";

const HELPERS: &str = r#"import json as _json
def tools(query=""):
    return _json.loads(_galaxy(_json.dumps({"list": query})))

def call(name, arguments=None, **kwargs):
    if arguments is not None and kwargs:
        raise TypeError("Pass a dictionary or keyword arguments")
    return _json.loads(_galaxy(_json.dumps({"call": {"name": name, "arguments": kwargs if arguments is None else arguments}})))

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
    )?;
    let limits = ResourceLimits::default()
        .max_feed_duration(Duration::from_secs(3))
        .max_recursion_depth(128);
    let mut output = String::new();
    let mut progress = runner.start(
        vec![],
        ResourceTracker::new(limits),
        PrintWriter::CollectString(&mut output, Some(MAX_BYTES)),
    )?;
    loop {
        match progress {
            RunProgress::Complete(value) => {
                if value != MontyObject::none() || output.is_empty() {
                    output.push_str(&value.to_string());
                }
                ensure!(output.len() <= MAX_BYTES, "code output too large");
                return Ok(output);
            }
            RunProgress::FunctionCall(call) => {
                ensure!(
                    call.function_name == "_galaxy"
                        && call.args.args().len() == 1
                        && call.args.kwargs().len() == 0,
                    "Unknown function {}. Use tools() or call(name, arguments)",
                    call.function_name
                );
                let payload = call
                    .args
                    .arg(0)
                    .and_then(|arg| arg.as_str())
                    .context("expected JSON request")?;
                ensure!(payload.len() <= MAX_BYTES, "tool request too large");
                send(Event::Request(serde_json::from_str(payload)?))?;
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
            RunProgress::ResolveFutures(_) => bail!("Async host calls are unsupported"),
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

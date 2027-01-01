//! Stable provider definitions. Search results enter history as ordinary tool responses.
use super::tool_schema;
use super::ToolRouter;
use anyhow::Context;
use glxy::agents::extension_manager::deferred::DeferredTool;
use glxy::agents::ToolCallContext;
use rmcp::model::CallToolResult;
use rmcp::model::Content;
use rmcp::model::JsonObject;
use rmcp::model::Tool;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use serde_json::Value;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    /// Case-insensitive terms in the tool name or description. Empty lists all.
    query: String,
    /// Start at this result index for another page.
    #[serde(default)]
    offset: usize,
}

pub(super) fn tools() -> [Tool; 3] {
    let invocation = json!({
        "type": "object",
        "required": ["name", "arguments"],
        "additionalProperties": false,
        "properties": {
            "name": {"type": "string"},
            "arguments": {"type": "object", "additionalProperties": true}
        }
    });
    [
        Tool::new(
            "code",
            "Run Monty Python with top-level await. Each new script starts fresh. Reopen handles each time. tools(query='') is synchronous (no await) and lists tools including code-only executor operations and deferred MCPs. Use m = await get_executor('machine1') by name or ID from await call('list_executors'). Await m.read_file(path), m.write_file(path, content), m.shell(command), m.search(query), m.list_files(), m.close_editor(path, action) or m.call(name, **kwargs). Open configured or attached MCPs with server = await get_mcp(name). Inspect dir(server) and server.schemas before using await server.method(**kwargs). Attach once with server = await m.attach_mcp(name, [executable, *args]) or url= instead of argv. Verify the actual command and subcommands on the executor first. Only attachments support await server.detach(). Use await call(name, arguments) for other tools. asyncio.gather runs independent calls together. Normal permissions apply. No host OS access. Use await asyncio.sleep(seconds) for timers. With background=true, return a task ID immediately. Bare yield_to_model(data) notifies the model and continues in the background. Use answer = await yield_to_model(data) to pause for a JSON reply. Background results and errors wake the model. Cancel a running task with cancel=task. On status yielded, call this tool with resume set to the returned single-use ID and value set to your answer, or cancel with that ID. Pauses expire in 10 minutes. 64 host calls per script. Returns prints and final expression.",
            tool_schema::<glxy::agents::Script>(),
        ),
        Tool::new(
            "search_tools",
            "Find deferred MCP tools on the session server and live executors. Returns names, descriptions, input schemas and server instructions. Use call_tool to invoke a result.",
            tool_schema::<Search>(),
        ),
        Tool::new(
            "call_tool",
            "Invoke a deferred MCP tool using the exact name from search_tools and an arguments object matching its inputSchema.",
            invocation.as_object().expect("object schema").clone(),
        ),
    ]
}

impl ToolRouter {
    pub(super) async fn search_tools(
        &self,
        ctx: &ToolCallContext,
        args: Option<JsonObject>,
    ) -> anyhow::Result<CallToolResult> {
        let Search { query, offset } =
            serde_json::from_value(Value::Object(args.context("Missing search arguments")?))?;
        let manager = self
            .connections
            .manager
            .upgrade()
            .context("Session closed")?;
        let entries = manager.deferred_tools(&ctx.session_id).await?;
        let query = query.to_lowercase();
        let mut matches = entries
            .iter()
            .filter(|entry| entry.matches(&query))
            .skip(offset);
        let tools: Vec<_> = matches
            .by_ref()
            .take(10)
            .map(DeferredTool::definition)
            .collect();
        let next = matches.next().map(|_| offset + tools.len());
        let result = json!({"tools":tools,"next_offset":next});
        Ok(CallToolResult::success(vec![Content::text(
            result.to_string(),
        )]))
    }
}

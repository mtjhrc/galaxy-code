use super::files;
use super::jobs;
use super::params::FileEditParams;
use super::params::FileReadParams;
use super::params::FileWriteParams;
use super::params::InspectParams;
use super::params::ShellParams;
use super::tool_schema;
use super::Routes;
use rmcp::model::JsonObject;
use rmcp::model::Tool;
use rmcp::model::ToolAnnotations;
use std::sync::Arc;

pub(super) fn build_tools(routes: &Routes) -> Vec<Tool> {
    let mut tools = vec![
        Tool::new("cd","Change this live executor's working directory for subsequent relative paths and commands. Use list_executors to inspect cwd.",tool_schema::<super::working_dir::Change>()),
        Tool::new("view_image","Inspect a PNG, JPEG, GIF or WebP file on an executor (up to 10 MiB and 32 megapixels). Returns an image.",tool_schema::<super::view_image::ViewImage>()),
        Tool::new("read","Read a UTF-8 file or editor:// draft, optionally by line range.", tool_schema::<FileReadParams>()),
        Tool::new(
            "shell".to_string(),
            String::from(
                "Execute a shell command in the executor. Use yield_ms=0 to start a background job. Returns output and status. If waiting_for_editor, read and edit the returned path and call close_editor. If running, use process_read."
            ),
            tool_schema::<ShellParams>(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Shell".to_string()),
            Some(false),
            Some(true),
            Some(false),
            Some(true),
        )),
        Tool::new(
            "analyze".to_string(),
            String::from(
                "Analyze code structure using tree-sitter AST parsing. \
                 Three auto-selected modes: \
                 1) Directory path → structure overview (file tree with LOC/function/class counts). \
                 2) File path → semantic details (functions, classes, imports, call counts). \
                 3) Any path + focus parameter → symbol call graph (incoming/outgoing chains)."
            ),
            serde_json::json!({
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string", "description": "File or directory path to analyze" },
                    "focus": { "type": "string", "description": "Symbol name to focus on (triggers call graph mode)" },
                    "max_depth": { "type": "integer", "description": "Directory recursion depth limit (default 3, 0=unlimited)" },
                    "follow_depth": { "type": "integer", "description": "Call graph traversal depth (default 2)" },
                    "force": { "type": "boolean", "description": "Allow large outputs without size warning" }
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .annotate(ToolAnnotations::from_raw(
            Some("Analyze".to_string()),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
        )),
        Tool::new(
            "list_skills",
            "Discover user skills on the selected executor.",
            JsonObject::from_iter([("type".into(), serde_json::json!("object"))]),
        ),
        Tool::new(
            "list_agents",
            "Discover user agents on the selected executor.",
            JsonObject::from_iter([("type".into(), serde_json::json!("object"))]),
        ),
    ];
    let mut list = tool_schema::<InspectParams>();
    list["properties"]
        .as_object_mut()
        .expect("inspection properties")
        .remove("query");
    let mut search = tool_schema::<InspectParams>();
    search.insert("required".into(), serde_json::json!(["query"]));
    search["properties"]["query"] = serde_json::json!({"type":"string","minLength":1});
    tools.extend([
        Tool::new(
            "list_files",
            "List files recursively, skipping hidden and ignored files.",
            list,
        ),
        Tool::new(
            "search",
            "Find literal case-sensitive text in UTF-8 files up to 1 MiB.",
            search,
        ),
        Tool::new(
            "write",
            "Create or overwrite a file or replace an editor:// draft.",
            tool_schema::<FileWriteParams>(),
        ),
        Tool::new(
            "edit",
            "Replace exact, unique text in a file or editor:// draft.",
            tool_schema::<FileEditParams>(),
        ),
        Tool::new(
            "apply_patch",
            "Update a single existing file or editor:// draft using a contextual patch.",
            tool_schema::<files::PatchArgs>(),
        ),
        Tool::new(
            "process_write",
            "Send input to a shell process.",
            tool_schema::<jobs::ProcessWriteParams>(),
        ),
        Tool::new(
            "process_read",
            "Read pending output and process status.",
            tool_schema::<jobs::ProcessReadParams>(),
        ),
        Tool::new(
            "process_stop",
            "Stop a shell process.",
            tool_schema::<jobs::ProcessStopParams>(),
        ),
    ]);
    if routes.targets.iter().any(|t| t.jobs.has_editor()) {
        tools.push(Tool::new(
            "close_editor",
            "Save or abort a draft and release the waiting command.",
            tool_schema::<jobs::CloseEditorParams>(),
        ));
    }
    for tool in &mut tools {
        match tool.name.as_ref() {
            "read" | "view_image" | "list_files" | "search" | "list_agents" | "list_skills" => {
                tool.annotations = Some(ToolAnnotations::new().read_only(true).open_world(false));
            }
            "write" | "edit" | "apply_patch" | "close_editor" => {
                tool.annotations = Some(
                    ToolAnnotations::new()
                        .read_only(false)
                        .destructive(true)
                        .open_world(false),
                );
            }
            _ => {}
        }
        let schema = Arc::make_mut(&mut tool.input_schema);
        schema
            .entry("properties")
            .or_insert_with(|| serde_json::json!({}))["executor"] =
            serde_json::json!({"type":"string","description":"Executor ID from list_executors"});
        schema
            .entry("required")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .expect("required array")
            .push(serde_json::json!("executor"));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn unified_tools_include_all_editing_and_process_operations() {
        let tools = build_tools(&Routes::default());
        let mut names: Vec<_> = tools.iter().map(|t| t.name.as_ref()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "analyze",
                "apply_patch",
                "cd",
                "edit",
                "list_agents",
                "list_files",
                "list_skills",
                "process_read",
                "process_stop",
                "process_write",
                "read",
                "search",
                "shell",
                "view_image",
                "write"
            ]
        );
        let shell = tools.iter().find(|t| t.name == "shell").unwrap();
        for key in ["tty", "yield_ms"] {
            assert!(shell.input_schema["properties"].get(key).is_some());
        }
    }
}

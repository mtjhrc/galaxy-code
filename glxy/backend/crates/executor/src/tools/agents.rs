use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use galaxy_code_executor_protocol::AgentInfo;
use galaxy_code_executor_protocol::ListAgentsParams;
use galaxy_code_executor_protocol::ListAgentsResponse;
use serde::Deserialize;
use tracing::warn;

const RECIPE_FILE_EXTENSIONS: &[&str] = &["yaml", "yml", "json"];

pub fn run_list_agents(params: ListAgentsParams) -> ListAgentsResponse {
    let agents = discover_sources(&params.working_dir);
    ListAgentsResponse { agents }
}

fn discover_sources(working_dir: &Path) -> Vec<AgentInfo> {
    let mut agents = Vec::new();
    let mut seen = HashSet::new();

    let home = dirs::home_dir();
    let config_dir = dirs::config_dir();

    let local_recipe_dirs: Vec<PathBuf> = vec![
        working_dir.to_path_buf(),
        working_dir.join(".goose/recipes"),
        working_dir.join(".agents/recipes"),
    ];

    let global_recipe_dirs: Vec<PathBuf> = std::env::var("GOOSE_RECIPE_PATH")
        .ok()
        .into_iter()
        .flat_map(|p| {
            let sep = if cfg!(windows) { ';' } else { ':' };
            p.split(sep).map(PathBuf::from).collect::<Vec<_>>()
        })
        .chain(
            [
                config_dir.as_ref().map(|c| c.join("glxy/recipes")),
                home.as_ref().map(|h| h.join(".agents/recipes")),
            ]
            .into_iter()
            .flatten(),
        )
        .collect();

    let local_agent_dirs: Vec<PathBuf> = vec![
        working_dir.join(".goose/agents"),
        working_dir.join(".claude/agents"),
        working_dir.join(".agents/agents"),
    ];

    let global_agent_dirs: Vec<PathBuf> = [
        home.as_ref().map(|h| h.join(".agents/agents")),
        config_dir.as_ref().map(|c| c.join("glxy/agents")),
        home.as_ref().map(|h| h.join(".claude/agents")),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in local_recipe_dirs {
        scan_recipes_from_dir(&dir, "recipe", &mut agents, &mut seen);
    }
    for dir in local_agent_dirs {
        scan_agents_from_dir(&dir, &mut agents, &mut seen);
    }
    for dir in global_recipe_dirs {
        scan_recipes_from_dir(&dir, "recipe", &mut agents, &mut seen);
    }
    for dir in global_agent_dirs {
        scan_agents_from_dir(&dir, &mut agents, &mut seen);
    }

    agents
}

// ---------------------------------------------------------------------------
// Recipe scanning
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RecipeFrontmatter {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
}

fn scan_recipes_from_dir(
    dir: &Path,
    kind: &str,
    agents: &mut Vec<AgentInfo>,
    seen: &mut HashSet<String>,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !RECIPE_FILE_EXTENSIONS.contains(&ext) {
            continue;
        }

        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();

        if name.is_empty() || seen.contains(&name) {
            continue;
        }

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                warn!("Failed to read recipe {}: {}", path.display(), e);
                continue;
            }
        };

        let meta: RecipeFrontmatter = serde_yaml::from_str(&content).unwrap_or(RecipeFrontmatter {
            title: None,
            description: None,
            instructions: None,
        });

        let description = meta
            .description
            .unwrap_or_else(|| meta.title.clone().unwrap_or_default());

        seen.insert(name.clone());
        agents.push(AgentInfo {
            name,
            description,
            content: meta.instructions.unwrap_or_default(),
            path: path.to_string_lossy().into_owned(),
            kind: kind.to_string(),
            model: None,
        });
    }
}

// ---------------------------------------------------------------------------
// Agent scanning (.md files with YAML frontmatter)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct AgentMetadata {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

fn scan_agents_from_dir(dir: &Path, agents: &mut Vec<AgentInfo>, seen: &mut HashSet<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "md" {
            continue;
        }

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                warn!("Failed to read agent file {}: {}", path.display(), e);
                continue;
            }
        };

        let Some((metadata, body)) = parse_agent_frontmatter(&content, &path) else {
            continue;
        };

        if seen.contains(&metadata.name) {
            continue;
        }

        let description = metadata.description.unwrap_or_else(|| {
            metadata
                .model
                .as_ref()
                .map(|m| format!("Agent ({m})"))
                .unwrap_or_else(|| "Agent".to_string())
        });

        let model = metadata.model.clone();
        seen.insert(metadata.name.clone());
        agents.push(AgentInfo {
            name: metadata.name,
            description,
            content: body,
            path: path.to_string_lossy().into_owned(),
            kind: "agent".to_string(),
            model,
        });
    }
}

fn parse_agent_frontmatter(content: &str, path: &Path) -> Option<(AgentMetadata, String)> {
    let parts: Vec<&str> = content.split("---").collect();
    if parts.len() < 3 {
        return None;
    }
    let yaml = parts[1].trim();
    let body = parts[2..].join("---").trim().to_string();

    match serde_yaml::from_str::<AgentMetadata>(yaml) {
        Ok(meta) => Some((meta, body)),
        Err(e) => {
            // Only warn on real parse errors, not missing-field errors (non-agent markdown)
            if !e.to_string().contains("missing field") {
                warn!("Failed to parse agent file {}: {}", path.display(), e);
            }
            None
        }
    }
}

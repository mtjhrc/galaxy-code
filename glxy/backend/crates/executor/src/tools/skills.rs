use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use galaxy_code_executor_protocol::ListSkillsParams;
use galaxy_code_executor_protocol::ListSkillsResponse;
use galaxy_code_executor_protocol::SkillInfo;
use serde::Deserialize;
use tracing::warn;

#[derive(Debug, Deserialize)]
struct SkillMetadata {
    name: String,
    description: String,
}

pub fn run_list_skills(params: ListSkillsParams) -> ListSkillsResponse {
    let skills = discover_skills(&params.working_dir);
    ListSkillsResponse { skills }
}

fn discover_skills(working_dir: &Path) -> Vec<SkillInfo> {
    let mut skills = Vec::new();
    let mut seen = HashSet::new();

    let home = dirs::home_dir();
    let config_dir = dirs::config_dir();

    let local_dirs = [
        working_dir.join(".goose/skills"),
        working_dir.join(".claude/skills"),
        working_dir.join(".agents/skills"),
    ];

    let global_dirs: Vec<PathBuf> = [
        home.as_ref().map(|h| h.join(".agents/skills")),
        config_dir.as_ref().map(|c| c.join("glxy/skills")),
        home.as_ref().map(|h| h.join(".claude/skills")),
        home.as_ref().map(|h| h.join(".config/agents/skills")),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in local_dirs.iter().chain(global_dirs.iter()) {
        skills.extend(scan_skills_from_dir(dir, &mut seen));
    }

    skills
}

fn should_skip_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some(".git") | Some(".hg") | Some(".svn")
    )
}

fn walk_files_recursively<F, G>(
    dir: &Path,
    visited_dirs: &mut HashSet<PathBuf>,
    should_descend: &mut G,
    visit_file: &mut F,
) where
    F: FnMut(&Path),
    G: FnMut(&Path) -> bool,
{
    let canonical_dir = match std::fs::canonicalize(dir) {
        Ok(path) => path,
        Err(_) => return,
    };

    if !visited_dirs.insert(canonical_dir) {
        return;
    }

    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if should_descend(&path) {
                walk_files_recursively(&path, visited_dirs, should_descend, visit_file);
            }
        } else if path.is_file() {
            visit_file(&path);
        }
    }
}

fn scan_skills_from_dir(dir: &Path, seen: &mut HashSet<String>) -> Vec<SkillInfo> {
    let mut skill_files = Vec::new();
    let mut visited_dirs = HashSet::new();

    walk_files_recursively(
        dir,
        &mut visited_dirs,
        &mut |path| !should_skip_dir(path),
        &mut |path| {
            if path.file_name().and_then(|n| n.to_str()) == Some("SKILL.md") {
                skill_files.push(path.to_path_buf());
            }
        },
    );

    let mut skills = Vec::new();
    for skill_file in skill_files {
        let Some(skill_dir) = skill_file.parent() else {
            continue;
        };
        let content = match std::fs::read_to_string(&skill_file) {
            Ok(c) => c,
            Err(e) => {
                warn!("Failed to read skill file {}: {}", skill_file.display(), e);
                continue;
            }
        };

        let Some((metadata, body)) = parse_frontmatter::<SkillMetadata>(&content) else {
            continue;
        };

        if metadata.name.contains('/') {
            warn!("Skill name '{}' contains '/', skipping", metadata.name);
            continue;
        }

        if seen.contains(&metadata.name) {
            continue;
        }

        // Collect supporting files inside the skill directory (excluding SKILL.md itself).
        let mut supporting_files = Vec::new();
        let mut visited_support = HashSet::new();
        walk_files_recursively(
            skill_dir,
            &mut visited_support,
            &mut |path| !should_skip_dir(path) && !path.join("SKILL.md").is_file(),
            &mut |path| {
                if path.file_name().and_then(|n| n.to_str()) != Some("SKILL.md")
                    && let Ok(rel) = path.strip_prefix(skill_dir)
                {
                    supporting_files.push(rel.to_string_lossy().replace('\\', "/"));
                }
            },
        );

        seen.insert(metadata.name.clone());
        skills.push(SkillInfo {
            name: metadata.name,
            description: metadata.description,
            content: body,
            path: skill_dir.to_string_lossy().into_owned(),
            builtin: false,
            supporting_files,
        });
    }
    skills
}

fn parse_frontmatter<T: for<'de> serde::Deserialize<'de>>(content: &str) -> Option<(T, String)> {
    let parts: Vec<&str> = content.split("---").collect();
    if parts.len() < 3 {
        return None;
    }
    let yaml_content = parts[1].trim();
    let metadata: T = serde_yaml::from_str(yaml_content).ok()?;
    let body = parts[2..].join("---").trim().to_string();
    Some((metadata, body))
}

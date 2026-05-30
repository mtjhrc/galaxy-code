pub mod format;
pub mod graph;
pub mod languages;
pub mod parser;

use galaxy_code_executor_protocol::AnalyzeParams;
use galaxy_code_executor_protocol::AnalyzeResponse;
use ignore::WalkBuilder;
use parser::FileAnalysis;
use parser::Parser;
use rayon::prelude::*;
use std::path::Path;
use std::path::PathBuf;

pub fn run_analyze(params: AnalyzeParams) -> AnalyzeResponse {
    let path = &params.path;

    if !path.exists() {
        return AnalyzeResponse {
            content: format!("Error: path not found: {}", path.display()),
            is_error: true,
        };
    }

    if let Some(ref focus) = params.focus {
        focused_mode(
            path,
            focus,
            params.follow_depth,
            params.max_depth,
            params.force,
        )
    } else if path.is_file() {
        semantic_mode(path, params.force)
    } else {
        structure_mode(path, params.max_depth, params.force)
    }
}

fn analyze_file(path: &Path) -> Option<FileAnalysis> {
    let source = std::fs::read_to_string(path).ok()?;
    let parser = Parser::new();
    parser.analyze_file(path, &source)
}

fn collect_files(dir: &Path, max_depth: u32) -> Vec<PathBuf> {
    let mut builder = WalkBuilder::new(dir);
    if max_depth > 0 {
        builder.max_depth(Some(max_depth as usize));
    }
    builder
        .build()
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_some_and(|ft| ft.is_file()))
        .map(ignore::DirEntry::into_path)
        .collect()
}

fn structure_mode(dir: &Path, max_depth: u32, force: bool) -> AnalyzeResponse {
    let files = collect_files(dir, max_depth);
    let total_files = files.len();

    let analyses: Vec<FileAnalysis> = files.par_iter().filter_map(|f| analyze_file(f)).collect();

    let output = format::format_structure(&analyses, dir, max_depth, total_files);
    finish(output, force)
}

fn semantic_mode(path: &Path, force: bool) -> AnalyzeResponse {
    match analyze_file(path) {
        Some(analysis) => {
            let root = path.parent().unwrap_or(path);
            let output = format::format_semantic(&analysis, root);
            finish(output, force)
        }
        None => AnalyzeResponse {
            content: format!(
                "Error: could not analyze {} (unsupported language or binary file)",
                path.display()
            ),
            is_error: true,
        },
    }
}

fn focused_mode(
    path: &Path,
    symbol: &str,
    follow_depth: u32,
    max_depth: u32,
    force: bool,
) -> AnalyzeResponse {
    let files = if path.is_file() {
        vec![path.to_path_buf()]
    } else {
        collect_files(path, max_depth)
    };

    let analyses: Vec<FileAnalysis> = files.par_iter().filter_map(|f| analyze_file(f)).collect();

    let root = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    let g = graph::CallGraph::build(&analyses);
    let output = format::format_focused(symbol, &g, follow_depth, analyses.len(), root);
    finish(output, force)
}

fn finish(output: String, force: bool) -> AnalyzeResponse {
    match format::check_size(&output, force) {
        Ok(text) => AnalyzeResponse {
            content: text,
            is_error: false,
        },
        Err(warning) => AnalyzeResponse {
            content: warning,
            is_error: true,
        },
    }
}

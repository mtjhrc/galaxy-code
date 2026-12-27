//! Editor drafts scoped to a single active invocation on a managed process.
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::ProcessId;

pub const METHOD: &str = "process/editor";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct EditorInfo {
    pub path: String,
    pub original: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EditorAction {
    Save,
    Abort,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Draft {
    pub content: String,
    pub revision: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorRequest {
    pub process_id: ProcessId,
    pub path: String,
    pub operation: Operation,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Operation {
    Read,
    Write(Draft),
    Close { action: EditorAction },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Draft(Draft),
    Done,
}

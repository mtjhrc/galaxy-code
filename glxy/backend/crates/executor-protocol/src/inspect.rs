//! Bounded workspace inspection performed in the executor's filesystem.
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

pub const METHOD: &str = "tools/inspect";

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Inspect {
    ListFiles { path: PathBuf },
    Search { path: PathBuf, query: String },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Matches {
    pub lines: Vec<String>,
    pub truncated: bool,
}

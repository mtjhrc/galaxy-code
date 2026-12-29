//! A relay ID belongs to one parent connection. One outstanding request per
//! direction provides backpressure independently for each stream.
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::ByteChunk;

pub const METHOD: &str = "executor/relay";
pub const CHUNK_SIZE: usize = 32768;
pub const MAX_STREAMS: usize = 32;

/// Endpoint opened in the selected executor's environment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase")]
pub enum McpEndpoint {
    Stdio { command: Vec<String>, cwd: PathBuf },
    Http { url: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Relay {
    Open { path: PathBuf },
    OpenTransfer { endpoint: TransferEndpoint },
    Finish { id: u64 },
    OpenMcp { endpoint: McpEndpoint },
    Read { id: u64 },
    Write { id: u64, data: ByteChunk },
    Close { id: u64 },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Opened(u64),
    /// An empty chunk signals EOF.
    Data(ByteChunk),
    Done,
    Finished {
        output: String,
        truncated: bool,
    },
}

/// One side of a binary stream on a single executor. Files are staged
/// until Finish so cancelling a transfer never publishes a partial file.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TransferEndpoint {
    ReadFile { path: PathBuf },
    WriteFile { path: PathBuf, overwrite: bool },
    Produce { cwd: PathBuf, command: String },
    Consume { cwd: PathBuf, command: String },
}

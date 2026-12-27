//! A relay ID belongs to one parent connection. One outstanding request per
//! direction provides backpressure independently for each stream.
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::ByteChunk;

pub const METHOD: &str = "executor/relay";
pub const CHUNK_SIZE: usize = 32768;
pub const MAX_STREAMS: usize = 32;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Relay {
    Open { path: PathBuf },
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
}

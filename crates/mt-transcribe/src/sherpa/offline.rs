//! `SherpaOfflineWs`: fallback engine over `sherpa-onnx-ws`, one connection per utterance (BACKEND-SPEC 1.3.4).

use std::sync::Arc;

use futures::future::BoxFuture;
use tokio::sync::mpsc;

use super::SherpaServer;
use crate::Result;
use crate::engine::{
    Engine, EngineCaps, EngineEvent, FinishOutcome, OpenedStream, SourceStream, StreamHandle,
};

pub struct SherpaOfflineWs {
    server: Arc<SherpaServer>,
    caps: EngineCaps,
}

impl SherpaOfflineWs {
    pub fn new(server: Arc<SherpaServer>) -> Self {
        Self {
            server,
            caps: EngineCaps {
                streaming_partials: false,
                max_concurrent_streams: crate::constants::MAX_CONCURRENT_STREAMS,
                name: crate::constants::ENGINE_NAME_OFFLINE,
            },
        }
    }
}

impl Engine for SherpaOfflineWs {
    fn caps(&self) -> EngineCaps {
        self.caps.clone()
    }
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, Result<()>> {
        todo!()
    }
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, Result<OpenedStream>> {
        todo!()
    }
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()> {
        todo!()
    }
}

/// Collects gated audio into utterances: cut after 700 ms of gated-out audio following speech or at 15 s; min 0.4 s.
pub struct UtteranceChunker {
    buf: Vec<i16>,
    start_ms: Option<u64>,
    silence_ms: u64,
}

/// A closed utterance ready for one request.
pub struct Utterance {
    pub start_ms: u64,
    pub samples: Vec<i16>,
}

impl UtteranceChunker {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            start_ms: None,
            silence_ms: 0,
        }
    }

    /// `speech` = the gate let this chunk through.
    pub fn push(&mut self, offset_ms: u64, samples: &[i16], speech: bool) -> Option<Utterance> {
        todo!()
    }

    pub fn flush(&mut self) -> Option<Utterance> {
        todo!()
    }
}

impl Default for UtteranceChunker {
    fn default() -> Self {
        Self::new()
    }
}

pub struct OfflineStream {
    source: mt_core::ipc::Source,
    tx: mpsc::Sender<(u64, Vec<i16>)>,
}

impl StreamHandle for OfflineStream {
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> Result<()> {
        todo!()
    }
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome> {
        todo!()
    }
    fn abort(self: Box<Self>) {
        todo!()
    }
}

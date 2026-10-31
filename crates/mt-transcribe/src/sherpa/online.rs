//! `SherpaOnlineWs`: streaming engine over `sherpa-onnx-online-ws` (BACKEND-SPEC 1.3.3, lifecycle 4.6).

use std::sync::Arc;

use futures::future::BoxFuture;
use tokio::sync::mpsc;

use super::SherpaServer;
use crate::Result;
use crate::engine::{
    Engine, EngineCaps, EngineEvent, FinishOutcome, OpenedStream, SourceStream, StreamHandle,
};

pub struct SherpaOnlineWs {
    server: Arc<SherpaServer>,
    caps: EngineCaps,
}

impl SherpaOnlineWs {
    pub fn new(server: Arc<SherpaServer>) -> Self {
        Self {
            server,
            caps: EngineCaps {
                streaming_partials: true,
                max_concurrent_streams: crate::constants::MAX_CONCURRENT_STREAMS,
                name: crate::constants::ENGINE_NAME_ONLINE,
            },
        }
    }
}

impl Engine for SherpaOnlineWs {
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

/// One recognizer stream: writer task (push -> f32 LE binary), reader task (text -> `SegmentAccumulator`).
pub struct OnlineStream {
    source: mt_core::ipc::Source,
    tx: mpsc::Sender<(u64, Vec<i16>)>,
    queued_ms: u64,
}

impl StreamHandle for OnlineStream {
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

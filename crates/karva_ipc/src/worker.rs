//! Worker-side connection and event delivery.
//!
//! The worker owns a buffered writer and a small background flusher. Lifecycle
//! checkpoints that must survive a worker crash flush synchronously; ordinary
//! events are coalesced for the configured interval.

use std::io::{BufWriter, Write};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use karva_diagnostic::TestCaseResult;
use karva_python_semantic::{QualifiedFunctionName, QualifiedTestName, TestCacheKey};
use serde::Serialize;

use crate::messages::Messages;
use crate::protocol::{WireMessage, WorkerEvent, WorkerSelection};
use crate::transport::{ControllerEndpoint, ControllerStream};

mod flusher;
mod frames;

use flusher::EventFlusher;
use frames::{checkpoint, completion};

/// Cloneable worker-side writer shared with execution reporters.
#[derive(Clone)]
pub struct WorkerClient {
    /// Transport shared by reporter clones created for one worker process.
    connection: Arc<WorkerConnection>,
}

/// Controller requests to hand tests over, received while the worker runs.
///
/// Each item blocks until the next request, and iteration ends with the connection.
pub struct ReleaseRequests {
    messages: Messages<ControllerStream>,
}

impl Iterator for ReleaseRequests {
    /// Positions in the worker's assignment.
    type Item = Vec<usize>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.messages.next()? {
            Ok(WireMessage::ReleaseTests(positions)) => Some(positions),
            Ok(_) | Err(_) => None,
        }
    }
}

/// Serialized transport and its periodic delivery worker.
struct WorkerConnection {
    /// Buffered event stream protected against concurrent reporters.
    writer: Arc<Mutex<WorkerWriter>>,

    /// Background delivery for events buffered between synchronous flushes.
    flusher: EventFlusher,
}

/// Buffer and connection-local identity dictionary, updated under one writer lock.
struct WorkerWriter {
    stream: BufWriter<ControllerStream>,

    /// Function declared by the last successfully written checkpoint.
    function_name: Option<QualifiedFunctionName>,
}

impl WorkerClient {
    /// Connects to the controller and receives this worker's configuration and test selection.
    pub fn connect(
        endpoint: &ControllerEndpoint,
        run_id: &str,
        worker_id: usize,
    ) -> Result<(Self, WorkerSelection, ReleaseRequests)> {
        let stream = ControllerStream::connect(endpoint)?;
        stream.set_nodelay(true)?;
        stream.reserve_burst();
        let reader = stream.try_clone()?;
        let writer = Arc::new(Mutex::new(WorkerWriter {
            stream: BufWriter::new(stream),
            function_name: None,
        }));
        let flusher = EventFlusher::spawn(&writer)?;
        let client = Self {
            connection: Arc::new(WorkerConnection { writer, flusher }),
        };
        client.write(
            &WireMessage::Hello {
                run_id: run_id.to_string(),
                worker_id,
            },
            true,
        )?;
        let mut messages = Messages::new(reader);
        let selection = read_test_selection(&mut messages)?;
        Ok((client, selection, ReleaseRequests { messages }))
    }

    /// Queues one ordinary runtime state change.
    pub fn send_event(&self, event: WorkerEvent) -> Result<()> {
        let flush = match &event {
            WorkerEvent::TestFinished { result, .. } => {
                result.outcome().is_non_success() || result.is_flaky_failure()
            }
            WorkerEvent::InlineSnapshotUpdate { .. } => true,
            _ => false,
        };
        self.write(&WireMessage::Event(Box::new(event)), flush)
    }

    /// Queues one completed result without allocating a temporary wire event.
    pub fn send_test_finished(
        &self,
        cache_key: &TestCacheKey,
        result: &TestCaseResult,
    ) -> Result<()> {
        let flush = result.outcome().is_non_success() || result.is_flaky_failure();
        self.write(&completion(cache_key, result), flush)
    }

    /// Commits the active test identity before its setup or body can terminate the worker.
    pub fn checkpoint(&self, test_name: &QualifiedTestName) -> Result<()> {
        self.check_flush_error()?;
        let mut writer = self.lock_writer()?;
        let include_function = writer.function_name.as_ref() != Some(test_name.function_name());
        self.write_locked(
            &mut writer.stream,
            &checkpoint(test_name, include_function),
            true,
        )?;
        if include_function {
            writer.function_name = Some(test_name.function_name().clone());
        }
        Ok(())
    }

    /// Marks the worker complete and gracefully closes the connection.
    pub fn complete(self) -> Result<()> {
        self.write(
            &WireMessage::Event(Box::new(WorkerEvent::WorkerFinished)),
            false,
        )?;
        self.flush()?;
        self.connection.flusher.finish()?;
        self.check_flush_error()?;
        self.lock_writer()?
            .stream
            .get_ref()
            .shutdown()
            .context("failed to close Karva controller connection")
    }

    fn write(&self, message: &impl Serialize, flush: bool) -> Result<()> {
        self.check_flush_error()?;
        let mut writer = self.lock_writer()?;
        self.write_locked(&mut writer.stream, message, flush)
    }

    fn write_locked(
        &self,
        writer: &mut BufWriter<ControllerStream>,
        message: &impl Serialize,
        flush: bool,
    ) -> Result<()> {
        serde_json::to_writer(&mut *writer, message)
            .context("failed to serialize Karva worker event")?;
        writer
            .write_all(b"\n")
            .context("failed to frame Karva worker event")?;
        if flush {
            writer
                .flush()
                .context("failed to send Karva worker event")?;
            self.connection.flusher.mark_flushed();
        } else {
            self.connection.flusher.mark_pending();
        }
        Ok(())
    }

    /// Commits every event written so far to the controller connection.
    pub fn flush(&self) -> Result<()> {
        self.check_flush_error()?;
        let mut writer = self.lock_writer()?;
        writer
            .stream
            .flush()
            .context("failed to send Karva worker event")?;
        self.connection.flusher.mark_flushed();
        Ok(())
    }

    fn check_flush_error(&self) -> Result<()> {
        self.connection.flusher.check_error()
    }

    fn lock_writer(&self) -> Result<std::sync::MutexGuard<'_, WorkerWriter>> {
        self.connection
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("Karva controller connection lock poisoned"))
    }
}

/// Reads the controller's single startup response after worker authentication.
fn read_test_selection(messages: &mut Messages<ControllerStream>) -> Result<WorkerSelection> {
    let Some(message) = messages.next() else {
        bail!(
            "Karva controller connection closed before sending worker configuration and test paths"
        );
    };
    match message.context("failed to read Karva worker configuration and test paths")? {
        WireMessage::TestSelection(selection) => Ok(selection),
        WireMessage::Hello { .. }
        | WireMessage::TestCheckpoint { .. }
        | WireMessage::TestPassed { .. }
        | WireMessage::ReleaseTests(_)
        | WireMessage::Event(_) => {
            bail!("Karva controller sent an invalid worker startup message")
        }
    }
}

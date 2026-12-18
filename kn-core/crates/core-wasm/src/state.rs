//! One call's state: the `Store`'s data (spec p4/11 → Host functions). The linker and the
//! compiled code are shared by every tenant that runs one digest; everything of one call, its
//! tenant included, is here and nowhere else.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use wasmtime::ResourceLimiter;
use wasmtime::component::ResourceTable;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use crate::caps;
use crate::limits::Limits;
use crate::shares::Memory;
use crate::types::{Failure, Level, LogLine, ReadError};

/// The record reads a call may make, as the bindings give them: reads as the install's service
/// principal, on the write's own transaction. A future here runs wherever the bindings send it;
/// the guest's thread only waits for it.
pub trait Host: Send + 'static {
    /// One record by id, as a JSON text; none when it does not exist or cannot be seen.
    /// `remaining` is what is left of the call's deadline: the read's statement timeout.
    fn get<'a>(
        &'a mut self,
        collection: &'a str,
        id: &'a str,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Option<String>, ReadError>>;

    /// Up to `limit` records matching `filter`, in id order, each a JSON text.
    fn find<'a>(
        &'a mut self,
        collection: &'a str,
        filter: &'a str,
        limit: u32,
        remaining: Duration,
    ) -> BoxFuture<'a, Result<Vec<String>, ReadError>>;
}

/// A host for a capability that declares no reads: every read is `not-declared`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoReads;

impl Host for NoReads {
    fn get<'a>(&'a mut self, _: &'a str, _: &'a str, _: Duration) -> BoxFuture<'a, Result<Option<String>, ReadError>> {
        Box::pin(async { Err(ReadError::NotDeclared) })
    }

    fn find<'a>(
        &'a mut self,
        _: &'a str,
        _: &'a str,
        _: u32,
        _: Duration,
    ) -> BoxFuture<'a, Result<Vec<String>, ReadError>> {
        Box::pin(async { Err(ReadError::NotDeclared) })
    }
}

/// The epoch, counted: one tick is [`caps::EPOCH_TICK_MS`].
#[derive(Debug, Default)]
pub(crate) struct Ticks {
    now: AtomicU64,
    /// Times any guest gave its thread back at a tick.
    yields: AtomicU64,
}

impl Ticks {
    pub(crate) fn now(&self) -> u64 {
        self.now.load(Ordering::Relaxed)
    }

    pub(crate) fn advance(&self) {
        self.now.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn yielded(&self) {
        self.yields.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn yields(&self) -> u64 {
        self.yields.load(Ordering::Relaxed)
    }
}

/// The guest's log lines of one call, under its caps.
#[derive(Debug)]
pub(crate) struct Logs {
    pub(crate) lines: Vec<LogLine>,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
    pub(crate) dropped: u64,
    /// Bytes written to stdout and stderr since their last newline.
    partial: [Vec<u8>; 2],
}

impl Logs {
    pub(crate) fn new(limits: &Limits) -> Self {
        Self {
            lines: Vec::new(),
            bytes: 0,
            max_lines: limits.log_lines,
            max_bytes: limits.log_bytes,
            dropped: 0,
            partial: [Vec::new(), Vec::new()],
        }
    }

    /// The bytes a line may still take; 0 when no line may be added.
    pub(crate) fn room(&self) -> usize {
        if self.lines.len() >= self.max_lines {
            0
        } else {
            self.max_bytes - self.bytes
        }
    }

    /// Keeps `message`, cut to the room left, or drops it.
    pub(crate) fn push(&mut self, level: Level, message: &str) {
        let room = self.room();
        if room == 0 {
            self.dropped += 1;
            return;
        }
        let mut end = message.len().min(room);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        if end < message.len() {
            self.dropped += 1;
        }
        self.bytes += end;
        self.lines.push(LogLine {
            level,
            message: message[..end].to_owned(),
        });
    }

    /// Bytes of stdout (`stream` 0, `info`) or stderr (1, `warn`): each line is a `log` line.
    pub(crate) fn write(&mut self, stream: usize, bytes: &[u8]) {
        let level = if stream == 0 { Level::Info } else { Level::Warn };
        for byte in bytes {
            if *byte == b'\n' {
                let line = std::mem::take(&mut self.partial[stream]);
                self.push(level, &String::from_utf8_lossy(&line));
            } else if self.partial[stream].len() < self.max_bytes {
                self.partial[stream].push(*byte);
            }
        }
    }

    /// The kept lines; text without a final newline becomes a line, and one `truncated` line says
    /// lines were dropped.
    pub(crate) fn finish(&mut self) -> (Vec<LogLine>, u64) {
        for stream in 0..2 {
            if !self.partial[stream].is_empty() {
                let line = std::mem::take(&mut self.partial[stream]);
                self.push(
                    if stream == 0 { Level::Info } else { Level::Warn },
                    &String::from_utf8_lossy(&line),
                );
            }
        }
        let mut lines = std::mem::take(&mut self.lines);
        if self.dropped > 0 {
            lines.push(LogLine {
                level: Level::Warn,
                message: "truncated".to_owned(),
            });
        }
        (lines, self.dropped)
    }
}

pub(crate) type SharedLogs = Arc<Mutex<Logs>>;

pub(crate) fn with_logs<R>(logs: &SharedLogs, f: impl FnOnce(&mut Logs) -> R) -> R {
    f(&mut logs.lock().unwrap_or_else(PoisonError::into_inner))
}

/// What the limiter refused, if anything: it decides what a later trap means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Denied {
    /// The call's own cap.
    Cap,
    /// The process's budget or the tenant's share.
    Budget,
}

pub(crate) struct State {
    pub(crate) wasi: WasiCtx,
    pub(crate) table: ResourceTable,
    pub(crate) host: Box<dyn Host>,
    pub(crate) limits: Limits,
    /// The write's instant, since the Unix epoch.
    pub(crate) now: Duration,
    pub(crate) dry_run: bool,
    pub(crate) logs: SharedLogs,
    pub(crate) memory: Memory,
    pub(crate) ticks: Arc<Ticks>,
    /// The tick at which the call's deadline passes.
    pub(crate) deadline_tick: u64,
    pub(crate) host_calls: u64,
    /// Host fuel not yet taken from the store's fuel.
    pub(crate) debt: u64,
    pub(crate) reads: u32,
    pub(crate) read_bytes: usize,
    pub(crate) memory_peak: usize,
    pub(crate) denied: Option<Denied>,
    /// Why the host ended the call, when it did.
    pub(crate) failure: Option<Failure>,
}

impl State {
    pub(crate) fn past_deadline(&self) -> bool {
        self.ticks.now() >= self.deadline_tick
    }

    /// What is left of the deadline, at least 1 ms.
    pub(crate) fn remaining(&self) -> Duration {
        let ticks = self.deadline_tick.saturating_sub(self.ticks.now());
        Duration::from_millis((ticks * caps::EPOCH_TICK_MS).max(1))
    }
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl ResourceLimiter for State {
    fn memory_growing(&mut self, current: usize, desired: usize, _maximum: Option<usize>) -> wasmtime::Result<bool> {
        if desired > self.limits.memory_bytes {
            self.denied.get_or_insert(Denied::Cap);
            return Ok(false);
        }
        if !self.memory.grow(desired.saturating_sub(current)) {
            self.denied.get_or_insert(Denied::Budget);
            return Ok(false);
        }
        self.memory_peak = self.memory_peak.max(desired);
        Ok(true)
    }

    fn table_growing(&mut self, _current: usize, desired: usize, _maximum: Option<usize>) -> wasmtime::Result<bool> {
        if desired > caps::TABLE_ELEMENTS {
            self.denied.get_or_insert(Denied::Cap);
            return Ok(false);
        }
        Ok(true)
    }

    fn instances(&self) -> usize {
        caps::CORE_INSTANCES_PER_COMPONENT as usize + 1
    }

    fn tables(&self) -> usize {
        caps::TABLES_PER_COMPONENT as usize
    }

    fn memories(&self) -> usize {
        caps::MEMORIES_PER_COMPONENT as usize
    }
}

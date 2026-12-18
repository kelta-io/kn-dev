//! The host side of every import (spec p4/11 → Install checks, Host functions). Each allowed
//! interface is linked by name, one by one: never wasmtime-wasi's `add_to_linker_*`, which link
//! the whole command world, sockets included. [`LINKED`] is the list, and a test holds it equal
//! to [`crate::check::ALLOWED_IMPORTS`].
//!
//! The closures capture nothing. All they read is the `Store`'s data, made per call.

use bytes::Bytes;
use wasmtime::StoreContextMut;
use wasmtime::component::{HasData, Linker, Resource, ResourceTable, WasmStr};
use wasmtime_wasi::cli::{IsTerminal, StdoutStream, WasiCliView as _};
use wasmtime_wasi::filesystem::WasiFilesystemView as _;
use wasmtime_wasi::p2::bindings::{cli, clocks, filesystem, random};
use wasmtime_wasi::random::WasiRandom;
use wasmtime_wasi::{cli::WasiCli, filesystem::WasiFilesystem};
use wasmtime_wasi_io::poll::{DynPollable, Pollable, subscribe};
use wasmtime_wasi_io::streams::{OutputStream, StreamResult};

use crate::caps;
use crate::state::{SharedLogs, State, with_logs};
use crate::types::{Failure, Level, ReadError};

/// The interfaces the linker links, without their versions, in link order.
pub(crate) const LINKED: [&str; 24] = [
    "kn:extension/types",
    "kn:extension/log",
    "kn:extension/records",
    "kn:extension/write-context",
    "wasi:io/error",
    "wasi:io/poll",
    "wasi:io/streams",
    "wasi:clocks/wall-clock",
    "wasi:clocks/monotonic-clock",
    "wasi:random/random",
    "wasi:random/insecure",
    "wasi:random/insecure-seed",
    "wasi:cli/environment",
    "wasi:cli/exit",
    "wasi:cli/stdin",
    "wasi:cli/stdout",
    "wasi:cli/stderr",
    "wasi:cli/terminal-input",
    "wasi:cli/terminal-output",
    "wasi:cli/terminal-stdin",
    "wasi:cli/terminal-stdout",
    "wasi:cli/terminal-stderr",
    "wasi:filesystem/types",
    "wasi:filesystem/preopens",
];

/// The host ended the call; the reason is in the state.
#[derive(Debug, thiserror::Error)]
#[error("the host ended the call")]
pub(crate) struct Ended;

fn end(state: &mut State, failure: Failure) -> wasmtime::Error {
    state.failure.get_or_insert(failure);
    wasmtime::Error::new(Ended)
}

/// Takes what host calls owe from the store's fuel, plus `bytes` that crossed.
fn settle(ctx: &mut StoreContextMut<'_, State>, bytes: usize) -> wasmtime::Result<()> {
    let owed = ctx
        .data()
        .debt
        .saturating_add((bytes as u64).saturating_mul(caps::HOST_BYTE_FUEL));
    let fuel = ctx.get_fuel()?;
    if fuel < owed {
        ctx.set_fuel(0)?;
        ctx.data_mut().debt = 0;
        return Err(end(ctx.data_mut(), Failure::Fuel));
    }
    ctx.set_fuel(fuel - owed)?;
    ctx.data_mut().debt = 0;
    Ok(())
}

/// The frozen clocks (spec p4/11 → Determinism): the wall clock is the write's instant, the
/// monotonic clock reads 0, and a sleep is ready at once.
struct Frozen<'a> {
    now: std::time::Duration,
    table: &'a mut ResourceTable,
}

struct HasFrozen;

impl HasData for HasFrozen {
    type Data<'a> = Frozen<'a>;
}

fn frozen(state: &mut State) -> Frozen<'_> {
    Frozen {
        now: state.now,
        table: &mut state.table,
    }
}

impl clocks::wall_clock::Host for Frozen<'_> {
    fn now(&mut self) -> wasmtime::Result<clocks::wall_clock::Datetime> {
        // The write's instant has microseconds.
        Ok(clocks::wall_clock::Datetime {
            seconds: self.now.as_secs(),
            nanoseconds: self.now.subsec_micros() * 1000,
        })
    }

    fn resolution(&mut self) -> wasmtime::Result<clocks::wall_clock::Datetime> {
        Ok(clocks::wall_clock::Datetime {
            seconds: 0,
            nanoseconds: 1000,
        })
    }
}

struct Ready;

#[async_trait::async_trait]
impl Pollable for Ready {
    async fn ready(&mut self) {}
}

impl Frozen<'_> {
    fn ready(&mut self) -> wasmtime::Result<Resource<DynPollable>> {
        let ready = self.table.push(Ready)?;
        subscribe(self.table, ready)
    }
}

impl clocks::monotonic_clock::Host for Frozen<'_> {
    fn now(&mut self) -> wasmtime::Result<clocks::monotonic_clock::Instant> {
        Ok(0)
    }

    fn resolution(&mut self) -> wasmtime::Result<clocks::monotonic_clock::Duration> {
        Ok(1)
    }

    fn subscribe_instant(
        &mut self,
        _when: clocks::monotonic_clock::Instant,
    ) -> wasmtime::Result<Resource<DynPollable>> {
        self.ready()
    }

    fn subscribe_duration(
        &mut self,
        _duration: clocks::monotonic_clock::Duration,
    ) -> wasmtime::Result<Resource<DynPollable>> {
        self.ready()
    }
}

/// WASI stdout (`stream` 0) or stderr (1): `log` lines under the call's caps.
pub(crate) struct LogStream {
    pub(crate) logs: SharedLogs,
    pub(crate) stream: usize,
}

impl IsTerminal for LogStream {
    fn is_terminal(&self) -> bool {
        false
    }
}

impl StdoutStream for LogStream {
    fn async_stream(&self) -> Box<dyn tokio::io::AsyncWrite + Send + Sync> {
        Box::new(LogWriter {
            logs: SharedLogs::clone(&self.logs),
            stream: self.stream,
        })
    }

    fn p2_stream(&self) -> Box<dyn OutputStream> {
        Box::new(LogWriter {
            logs: SharedLogs::clone(&self.logs),
            stream: self.stream,
        })
    }
}

struct LogWriter {
    logs: SharedLogs,
    stream: usize,
}

#[async_trait::async_trait]
impl Pollable for LogWriter {
    async fn ready(&mut self) {}
}

impl OutputStream for LogWriter {
    fn write(&mut self, bytes: Bytes) -> StreamResult<()> {
        with_logs(&self.logs, |logs| logs.write(self.stream, &bytes));
        Ok(())
    }

    fn flush(&mut self) -> StreamResult<()> {
        Ok(())
    }

    fn check_write(&mut self) -> StreamResult<usize> {
        Ok(4096)
    }
}

impl tokio::io::AsyncWrite for LogWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        with_logs(&self.logs, |logs| logs.write(self.stream, buf));
        std::task::Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// `log.write`: the line is cut to the room left before it is copied.
fn log_write(mut ctx: StoreContextMut<'_, State>, (level, message): (Level, WasmStr)) -> wasmtime::Result<()> {
    let room = with_logs(&ctx.data().logs, |logs| logs.room());
    let (kept, len) = {
        let text = message.to_str(&ctx)?;
        let mut end = text.len().min(room);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        (text[..end].to_owned(), text.len())
    };
    settle(&mut ctx, kept.len())?;
    with_logs(&ctx.data().logs, |logs| {
        if room == 0 || kept.len() < len {
            logs.dropped += 1;
        }
        if room > 0 {
            logs.push(level, &kept);
        }
    });
    Ok(())
}

/// A name argument of `records`: none when it is over [`caps::NAME_BYTES`], with nothing copied.
fn name(ctx: &StoreContextMut<'_, State>, value: &WasmStr) -> wasmtime::Result<Option<String>> {
    let text = value.to_str(ctx)?;
    Ok((text.len() <= caps::NAME_BYTES).then(|| text.into_owned()))
}

/// Counts one read against `wasm.write.max-reads`.
fn count_read(state: &mut State) -> Result<(), ReadError> {
    if state.reads >= state.limits.reads {
        return Err(ReadError::LimitExceeded);
    }
    state.reads += 1;
    Ok(())
}

/// After a read: its bytes against the call's read budget, the fuel they cost, and the deadline,
/// which is checked when the read returns (a read in flight is never abandoned).
fn after_read<T>(
    ctx: &mut StoreContextMut<'_, State>,
    sent: usize,
    result: Result<T, ReadError>,
    size: impl Fn(&T) -> usize,
) -> wasmtime::Result<Result<T, ReadError>> {
    if ctx.data().past_deadline() {
        return Err(end(ctx.data_mut(), Failure::Deadline));
    }
    let result = match result {
        Ok(value) => {
            let bytes = size(&value);
            let state = ctx.data_mut();
            if state.read_bytes.saturating_add(bytes) > state.limits.output_bytes {
                // Nothing is copied into the guest.
                Err(ReadError::LimitExceeded)
            } else {
                state.read_bytes += bytes;
                settle(ctx, sent + bytes)?;
                return Ok(Ok(value));
            }
        }
        Err(error) => Err(error),
    };
    settle(ctx, sent)?;
    Ok(result)
}

type Get = (Result<Option<String>, ReadError>,);
type Find = (Result<Vec<String>, ReadError>,);

async fn records_get(
    mut ctx: StoreContextMut<'_, State>,
    (collection, id): (WasmStr, WasmStr),
) -> wasmtime::Result<Get> {
    let (Some(collection), id) = (name(&ctx, &collection)?, name(&ctx, &id)?) else {
        settle(&mut ctx, 0)?;
        return Ok((Err(ReadError::NotDeclared),));
    };
    let Some(id) = id else {
        settle(&mut ctx, 0)?;
        return Ok((Ok(None),));
    };
    if let Err(error) = count_read(ctx.data_mut()) {
        settle(&mut ctx, 0)?;
        return Ok((Err(error),));
    }
    let remaining = ctx.data().remaining();
    let result = ctx.data_mut().host.get(&collection, &id, remaining).await;
    let sent = collection.len() + id.len();
    Ok((after_read(&mut ctx, sent, result, |record| {
        record.as_ref().map_or(0, String::len)
    })?,))
}

async fn records_find(
    mut ctx: StoreContextMut<'_, State>,
    (collection, filter, limit): (WasmStr, WasmStr, u32),
) -> wasmtime::Result<Find> {
    let Some(collection) = name(&ctx, &collection)? else {
        settle(&mut ctx, 0)?;
        return Ok((Err(ReadError::NotDeclared),));
    };
    let filter = {
        let text = filter.to_str(&ctx)?;
        (text.len() <= caps::FILTER_BYTES).then(|| text.into_owned())
    };
    let Some(filter) = filter else {
        settle(&mut ctx, 0)?;
        return Ok((Err(ReadError::InvalidFilter(format!(
            "a filter is at most {} bytes",
            caps::FILTER_BYTES
        ))),));
    };
    if let Err(error) = count_read(ctx.data_mut()) {
        settle(&mut ctx, 0)?;
        return Ok((Err(error),));
    }
    let limit = limit.min(ctx.data().limits.read_records);
    let remaining = ctx.data().remaining();
    let result = ctx.data_mut().host.find(&collection, &filter, limit, remaining).await;
    // A host that answers more than it was asked for is cut to the limit.
    let result = result.map(|mut records| {
        records.truncate(limit as usize);
        records
    });
    let sent = collection.len() + filter.len();
    Ok((after_read(&mut ctx, sent, result, |records| {
        records.iter().map(String::len).sum()
    })?,))
}

/// Links one interface of [`LINKED`]. A name without an arm here fails the build of the linker,
/// so the list and the links cannot drift apart.
fn link(l: &mut Linker<State>, interface: &str) -> wasmtime::Result<()> {
    use wasmtime_wasi_io::bindings::wasi::io;
    match interface {
        // Only types: an empty instance.
        "kn:extension/types" => {
            l.instance("kn:extension/types@1.0.0")?;
        }
        "kn:extension/log" => l.instance("kn:extension/log@1.0.0")?.func_wrap("write", log_write)?,
        "kn:extension/records" => {
            let mut records = l.instance("kn:extension/records@1.0.0")?;
            records.func_wrap_async("get", |ctx, params| Box::new(records_get(ctx, params)))?;
            records.func_wrap_async("find", |ctx, params| Box::new(records_find(ctx, params)))?;
        }
        "kn:extension/write-context" => l
            .instance("kn:extension/write-context@1.0.0")?
            .func_wrap("dry-run", |ctx: StoreContextMut<'_, State>, (): ()| {
                Ok((ctx.data().dry_run,))
            })?,
        "wasi:io/error" => io::error::add_to_linker::<State, HasIo>(l, |s| &mut s.table)?,
        "wasi:io/poll" => io::poll::add_to_linker::<State, HasIo>(l, |s| &mut s.table)?,
        "wasi:io/streams" => io::streams::add_to_linker::<State, HasIo>(l, |s| &mut s.table)?,
        "wasi:clocks/wall-clock" => clocks::wall_clock::add_to_linker::<State, HasFrozen>(l, frozen)?,
        "wasi:clocks/monotonic-clock" => clocks::monotonic_clock::add_to_linker::<State, HasFrozen>(l, frozen)?,
        "wasi:random/random" => random::random::add_to_linker::<State, WasiRandom>(l, |s| s.wasi.random())?,
        "wasi:random/insecure" => random::insecure::add_to_linker::<State, WasiRandom>(l, |s| s.wasi.random())?,
        "wasi:random/insecure-seed" => {
            random::insecure_seed::add_to_linker::<State, WasiRandom>(l, |s| s.wasi.random())?
        }
        "wasi:cli/environment" => cli::environment::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/exit" => cli::exit::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/stdin" => cli::stdin::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/stdout" => cli::stdout::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/stderr" => cli::stderr::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/terminal-input" => cli::terminal_input::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/terminal-output" => cli::terminal_output::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/terminal-stdin" => cli::terminal_stdin::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/terminal-stdout" => cli::terminal_stdout::add_to_linker::<State, WasiCli>(l, State::cli)?,
        "wasi:cli/terminal-stderr" => cli::terminal_stderr::add_to_linker::<State, WasiCli>(l, State::cli)?,
        // Linked only so standard libraries link: with no preopen, no path can be opened.
        "wasi:filesystem/types" => filesystem::types::add_to_linker::<State, WasiFilesystem>(l, State::filesystem)?,
        "wasi:filesystem/preopens" => {
            filesystem::preopens::add_to_linker::<State, WasiFilesystem>(l, State::filesystem)?
        }
        other => wasmtime::bail!("no host for {other}"),
    }
    Ok(())
}

/// The linker: exactly [`LINKED`], and nothing else.
pub(crate) fn linker(engine: &wasmtime::Engine) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::<State>::new(engine);
    for interface in LINKED {
        link(&mut linker, interface)?;
    }
    Ok(linker)
}

struct HasIo;

impl HasData for HasIo {
    type Data<'a> = &'a mut ResourceTable;
}

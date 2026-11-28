//! The console's audio decoder (`xapu.dll`): Opus packets in, float PCM out.
//!
//! A title connects once for one kind of processing, gets a block of memory
//! for its packets and output, and then queues per-stream commands
//! (activate, process, reset, deactivate) and dequeues one result per
//! command. The order of results is the order of commands.
//!
//! The console decodes beside the title: a command is queued and the title's
//! audio thread goes on, and asks for the result later ("not yet" is an
//! answer it polls for). So do we, with a few threads of our own
//! (`VICTORY_APU_THREADS`, 3 unless set), one stream's commands in their
//! order and several streams at a time. With `VICTORY_APU_THREADS=0` each
//! command is decoded as it is queued, on the title's thread, and its result
//! is ready at once: as it was until 2026-11-28, when that thread was found
//! busy 96 % of the time in the title's boat mission on a six-core laptop
//! held to 2 GHz by its heat (40 % of that the decoding here), and its sound
//! broke up.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::Layout;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};

use opus_pure::OpusDecoder;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
const QUEUE_FULL: HRESULT = 0x8AC8_1000_u32 as i32;
/// No result yet, which titles poll for.
pub(crate) const PENDING_RESULTS: HRESULT = 0x8AC8_1001_u32 as i32;
const INVALID_COMMAND: HRESULT = 0x8AC8_1002_u32 as i32;
const INVALID_STREAM: HRESULT = 0x8AC8_1003_u32 as i32;
const ALREADY_ACTIVE: HRESULT = 0x8AC8_1005_u32 as i32;
const BAD_PACKET: HRESULT = 0x8AC8_1008_u32 as i32;

/// Processing kinds; only plain decoding is implemented.
const DECODE_OPUS: u32 = 1;

const ACTIVATE: u32 = 1;
const DEACTIVATE: u32 = 2;
const PROCESS: u32 = 3;
const NOTIFY: u32 = 4;
const RESET: u32 = 5;

/// Command option: signal the connection's event when the result is ready.
const SIGNAL: u32 = 1;
/// Connect options.
const DEINTERLEAVED_OUTPUT: u32 = 4;
const RESULT_EVENT: u32 = 8;

/// The longest Opus packet duration at 48 kHz (120 ms).
const MAX_FRAMES: usize = 5760;

#[repr(C)]
pub struct ConnectInput {
    process: u32,
    streams: u32,
    commands_per_stream: u32,
    memory: u32,
    frames_per_output: u32,
    options: u32,
}

#[repr(C)]
pub struct ConnectOutput {
    memory: *mut c_void,
    result_event: HANDLE,
}

/// What every command starts with, and what its result echoes.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct CommandId {
    kind: u32,
    stream: u32,
    sequence: u32,
    options: u32,
    context: u64,
}

#[repr(C, packed)]
struct Activate {
    id: CommandId,
    channels: u32,
    init_length: u32,
    init: *const c_void,
    start_pitch: f32,
    processing_length: u32,
    processing: *mut c_void,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Process {
    id: CommandId,
    pitch_ramp: f32,
    target_pitch: f32,
    first_frame: u32,
    frame_count: u32,
    input_length: u32,
    input: *const u8,
    output_length: u32,
    output: *mut u8,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct ApuResult {
    id: CommandId,
    state: u32,
    state_data: u64,
    usec: u64,
    error: HRESULT,
    frames: u32,
    output_length: u32,
    output: *mut u8,
    pitch: f32,
    input_length: u32,
    input: *const u8,
}

// SAFETY: the raw pointers are title addresses carried through, never
// dereferenced after the result is made.
unsafe impl Send for ApuResult {}

pub struct Connection {
    memory: *mut u8,
    layout: Layout,
    per_stream: u32,
    /// Threads of ours that decode for it (0: each command as it is queued).
    threads: usize,
    shared: Arc<Shared>,
}

/// The result event's handle (null: none).
struct Event(HANDLE);

// SAFETY: a handle of the system's, only signalled and closed.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

/// What a connection's handle and the threads that decode for it share.
struct Shared {
    event: Event,
    options: u32,
    state: Mutex<State>,
    /// Told when a stream's turn ends: `XApuDisconnect` waits for the last.
    idle: Condvar,
}

struct State {
    streams: Vec<Stream>,
    /// Results not yet dequeued, per stream.
    queued: Vec<u32>,
    /// Results not yet dequeued, in their commands' order.
    results: VecDeque<Slot>,
    /// The number of the first of `results`' command, counted from the
    /// connection's first.
    first: u64,
    commands: u32,
    dequeued: u32,
    /// Commands not done yet, and streams a thread of ours is at.
    pending: usize,
    turns: usize,
}

#[derive(Default)]
struct Stream {
    decoder: Option<OpusDecoder>,
    /// Its commands not done yet, in order (with threads of ours).
    jobs: VecDeque<Job>,
    /// A thread of ours is at its commands: it takes those queued meanwhile.
    busy: bool,
}

/// A command's result, or its place while the command is not done.
struct Slot {
    result: ApuResult,
    done: bool,
    /// The event is to be signalled once the result can be dequeued.
    signal: bool,
}

/// What a command asks.
enum Work {
    Activate(u32),
    Deactivate,
    Reset,
    Notify,
    Process(Process),
}

struct Job {
    /// Its result's number, as [`State::first`] counts.
    number: u64,
    id: CommandId,
    work: Work,
}

// SAFETY: a process command's pointers are addresses in the connection's
// memory, which stays until every command is done (`XApuDisconnect`).
unsafe impl Send for Job {}

fn lock(c: &Shared) -> std::sync::MutexGuard<'_, State> {
    c.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Threads of ours that decode beside the title (`VICTORY_APU_THREADS`, 0 to
/// 8; 3 unless set; 0: none, see the top).
fn threads_asked() -> usize {
    #[cfg(test)]
    {
        tests::THREADS.with(|t| t.get())
    }
    #[cfg(not(test))]
    {
        static ASKED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *ASKED.get_or_init(|| {
            std::env::var("VICTORY_APU_THREADS").ok().and_then(|v| v.trim().parse::<usize>().ok()).map_or(3, |n| n.min(8))
        })
    }
}

/// Since the start: commands queued for threads of ours, "not yet" answered
/// to the title with results still being made, and the most commands that
/// were not done at once.
static BESIDE: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The threads that decode, and the streams that wait for one.
mod pool {
    use std::collections::VecDeque;
    use std::sync::{Arc, Condvar, Mutex};

    pub(super) struct Turn {
        pub(super) shared: Arc<super::Shared>,
        pub(super) stream: usize,
    }

    static WAITING: Mutex<VecDeque<Turn>> = Mutex::new(VecDeque::new());
    static WAKE: Condvar = Condvar::new();

    /// A stream with commands and no thread at them: the next free thread's
    /// (`threads` of them are started with the first).
    pub(super) fn give(turn: Turn, threads: usize) {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            for n in 0..threads.max(1) {
                let made = std::thread::Builder::new().name(format!("victory-apu-{n}")).spawn(serve);
                if let Err(error) = made {
                    tracing::warn!(%error, "audio decoder: a decoding thread was not made");
                }
            }
        });
        WAITING.lock().unwrap_or_else(|e| e.into_inner()).push_back(turn);
        WAKE.notify_one();
    }

    fn serve() {
        // The title's audio thread waits for what is made here, a few
        // milliseconds of sound at a time.
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
            // SAFETY: this thread's own priority.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        }
        loop {
            let turn = {
                let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(turn) = waiting.pop_front() {
                        break turn;
                    }
                    waiting = WAKE.wait(waiting).unwrap_or_else(|e| e.into_inner());
                }
            };
            super::turn(&turn.shared, turn.stream);
        }
    }
}

/// A thread of ours at one stream: its commands in order, until none is
/// left.
fn turn(shared: &Shared, stream: usize) {
    let mut state = lock(shared);
    loop {
        let Some(job) = state.streams[stream].jobs.pop_front() else {
            state.streams[stream].busy = false;
            state.turns -= 1;
            break;
        };
        // (No other thread is at this stream while it is busy.)
        let mut decoder = state.streams[stream].decoder.take();
        drop(state);
        let result = run(&mut decoder, shared.options, job.id, &job.work);
        state = lock(shared);
        state.streams[stream].decoder = decoder;
        let at = job.number.saturating_sub(state.first) as usize;
        if let Some(slot) = state.results.get_mut(at) {
            slot.result = result;
            slot.done = true;
        }
        state.pending -= 1;
        signal_ready(shared, &mut state);
    }
    drop(state);
    shared.idle.notify_all();
}

/// Signals the event for the commands that asked for it and whose results can
/// be dequeued now (they and all before them are done).
fn signal_ready(shared: &Shared, state: &mut State) {
    if shared.event.0.is_null() {
        return;
    }
    let mut signal = false;
    for slot in state.results.iter_mut().take_while(|slot| slot.done) {
        signal |= std::mem::take(&mut slot.signal);
    }
    if signal {
        // SAFETY: our event, open until the connection goes.
        unsafe { SetEvent(shared.event.0) };
    }
}

/// Does one command of a stream: what it leaves of the stream's decoder, and
/// its result.
fn run(decoder: &mut Option<OpusDecoder>, options: u32, id: CommandId, work: &Work) -> ApuResult {
    let mut result = ApuResult {
        id,
        state: 0,
        state_data: 0,
        usec: 0,
        error: S_OK,
        frames: 0,
        output_length: 0,
        output: std::ptr::null_mut(),
        pitch: 1.0,
        input_length: 0,
        input: std::ptr::null(),
    };
    match work {
        Work::Activate(channels) => {
            let (stream, channels) = (id.stream, *channels);
            tracing::debug!(stream, channels, "Opus stream activated");
            result.error = if decoder.is_some() {
                ALREADY_ACTIVE
            } else if !(1..=2).contains(&channels) {
                E_INVALIDARG
            } else {
                match OpusDecoder::new(48_000, channels as usize) {
                    Ok(d) => {
                        *decoder = Some(d);
                        S_OK
                    }
                    Err(_) => E_INVALIDARG,
                }
            };
        }
        Work::Deactivate => *decoder = None,
        Work::Reset => {
            if let Some(d) = decoder {
                let _ = d.reset_state();
            }
        }
        Work::Notify => {}
        Work::Process(command) => match decoder {
            Some(d) => process(d, options, command, &mut result),
            None => result.error = INVALID_STREAM,
        },
    }
    result
}

pub extern "system" fn XApuConnect(
    input: *const ConnectInput,
    output: *mut ConnectOutput,
    handle: *mut *mut Connection,
) -> HRESULT {
    if input.is_null() || output.is_null() || handle.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null.
    let input = unsafe { &*input };
    if !(1..=500).contains(&input.streams)
        || !(1..=16).contains(&input.commands_per_stream)
        || input.memory == 0
    {
        return E_INVALIDARG;
    }
    if input.process != DECODE_OPUS {
        // shortcut: rate conversion (decode-convert, PCM convert) is not
        // implemented; add a resampler if a title connects for it.
        tracing::warn!(
            process = input.process,
            "audio decoder: processing kind not implemented"
        );
        return E_NOTIMPL;
    }
    if input.frames_per_output != 0 {
        return E_INVALIDARG;
    }
    let Ok(layout) = Layout::from_size_align(input.memory as usize, 16) else {
        return E_INVALIDARG;
    };
    // SAFETY: non-zero size.
    let memory = unsafe { std::alloc::alloc_zeroed(layout) };
    if memory.is_null() {
        return E_OUTOFMEMORY;
    }
    let event = if input.options & RESULT_EVENT != 0 {
        // SAFETY: plain auto-reset event, no name.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            // SAFETY: allocated above with `layout`.
            unsafe { std::alloc::dealloc(memory, layout) };
            return E_OUTOFMEMORY;
        }
        event
    } else {
        std::ptr::null_mut()
    };
    let streams = input.streams as usize;
    let threads = threads_asked();
    tracing::info!(
        streams,
        memory = input.memory,
        options = input.options,
        threads,
        "audio decoder connected (VICTORY_APU_THREADS: threads of ours that decode beside the title's; 0: none)"
    );
    let connection = Box::new(Connection {
        memory,
        layout,
        per_stream: input.commands_per_stream,
        threads,
        shared: Arc::new(Shared {
            event: Event(event),
            options: input.options,
            state: Mutex::new(State {
                streams: (0..streams).map(|_| Stream::default()).collect(),
                queued: vec![0; streams],
                results: VecDeque::new(),
                first: 0,
                commands: 0,
                dequeued: 0,
                pending: 0,
                turns: 0,
            }),
            idle: Condvar::new(),
        }),
    });
    // SAFETY: checked non-null.
    unsafe {
        output.write(ConnectOutput {
            memory: memory.cast(),
            result_event: event,
        });
        handle.write(Box::into_raw(connection));
    }
    S_OK
}

pub extern "system" fn XApuDisconnect(handle: *mut Connection) -> HRESULT {
    if handle.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XApuConnect`; disconnected once.
    let connection = unsafe { Box::from_raw(handle) };
    {
        // The commands still being done read and write the memory let go
        // below, and signal the event.
        let mut state = lock(&connection.shared);
        while state.pending > 0 || state.turns > 0 {
            state = connection.shared.idle.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
    if !connection.shared.event.0.is_null() {
        // SAFETY: our event; no thread of ours is at this connection any more.
        unsafe { CloseHandle(connection.shared.event.0) };
    }
    // SAFETY: allocated in `XApuConnect` with this layout.
    unsafe { std::alloc::dealloc(connection.memory, connection.layout) };
    S_OK
}

pub extern "system" fn XApuEnqueueCommand(
    handle: *mut Connection,
    command: *const CommandId,
    total: *mut u32,
) -> HRESULT {
    if handle.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XApuConnect`; every command starts with an id.
    let (connection, id) = unsafe { (&*handle, command.read_unaligned()) };
    let shared = &connection.shared;
    let mut state = lock(shared);
    let stream = id.stream as usize;
    if stream >= state.streams.len() {
        return INVALID_STREAM;
    }
    if state.queued[stream] >= connection.per_stream {
        return QUEUE_FULL;
    }
    let work = match id.kind {
        // SAFETY: an activate command is this struct.
        ACTIVATE => Work::Activate(unsafe { command.cast::<Activate>().read_unaligned() }.channels),
        DEACTIVATE => Work::Deactivate,
        RESET => Work::Reset,
        NOTIFY => Work::Notify,
        // SAFETY: a process command is this struct.
        PROCESS => Work::Process(unsafe { command.cast::<Process>().read_unaligned() }),
        _ => return INVALID_COMMAND,
    };
    let signal = id.options & SIGNAL != 0 && !shared.event.0.is_null();
    state.queued[stream] += 1;
    state.commands = state.commands.wrapping_add(1);
    if !total.is_null() {
        // SAFETY: optional out parameter.
        unsafe { total.write(state.commands) };
    }
    if connection.threads == 0 {
        // As it is queued, on the title's thread: its result is ready at once.
        let result = run(&mut state.streams[stream].decoder, shared.options, id, &work);
        state.results.push_back(Slot { result, done: true, signal: false });
        if signal {
            // SAFETY: our event.
            unsafe { SetEvent(shared.event.0) };
        }
        return S_OK;
    }
    // Beside the title: the result's place now, the result when a thread of
    // ours has done the command, after those the stream had before it.
    let number = state.first + state.results.len() as u64;
    let mut place = run(&mut None, 0, id, &Work::Notify);
    place.error = PENDING_RESULTS;
    state.results.push_back(Slot { result: place, done: false, signal });
    state.pending += 1;
    let (pending, of) = (state.pending as u64, &mut state.streams[stream]);
    of.jobs.push_back(Job { number, id, work });
    let free = !std::mem::replace(&mut of.busy, true);
    if free {
        state.turns += 1;
    }
    drop(state);
    use std::sync::atomic::Ordering::Relaxed;
    BESIDE[2].fetch_max(pending, Relaxed);
    let queued = BESIDE[0].fetch_add(1, Relaxed) + 1;
    if queued.is_multiple_of(100_000) {
        tracing::info!(
            "audio decoder: {queued} commands done beside the title so far by {} threads of ours (VICTORY_APU_THREADS); the title was answered \"not yet\" {} times while results were being made; the most commands not done at once: {}",
            connection.threads,
            BESIDE[1].load(Relaxed),
            BESIDE[2].load(Relaxed)
        );
    }
    if free {
        pool::give(pool::Turn { shared: shared.clone(), stream }, connection.threads);
    }
    S_OK
}

/// Decodes one packet into the command's output buffer, keeping the frames
/// from `first_frame` on, at most `frame_count` of them.
fn process(decoder: &mut OpusDecoder, options: u32, command: &Process, result: &mut ApuResult) {
    let channels = decoder.channels();
    let (input, input_length) = (command.input, command.input_length);
    let output = command.output;
    result.input = input;
    result.input_length = input_length;
    result.output = output;
    if input.is_null() || output.is_null() || input_length == 0 {
        result.error = E_INVALIDARG;
        return;
    }
    // SAFETY: the title's packet in its connection memory.
    let packet = unsafe { std::slice::from_raw_parts(input, input_length as usize) };
    // The decoded frames, in a buffer each thread keeps: one of the longest
    // packet's size was made, and filled with zeros, for every packet (46 KB
    // for 20 ms of a stereo stream, some thousand times a second).
    thread_local! {
        static PCM: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    PCM.with_borrow_mut(|pcm| {
        if pcm.len() < MAX_FRAMES * channels {
            pcm.resize(MAX_FRAMES * channels, 0.0);
        }
        decoded_into(decoder, options, command, result, packet, &mut pcm[..MAX_FRAMES * channels]);
    });
}

/// [`process`] with the packet and the room for its frames.
fn decoded_into(decoder: &mut OpusDecoder, options: u32, command: &Process, result: &mut ApuResult, packet: &[u8], pcm: &mut [f32]) {
    let channels = decoder.channels();
    let (output, output_length) = (command.output, command.output_length);
    let decoded = match decoder.decode(packet, MAX_FRAMES, pcm) {
        Ok(n) => n,
        Err(_) => {
            result.error = BAD_PACKET;
            return;
        }
    };
    let first = (command.first_frame as usize).min(decoded);
    let frames = (decoded - first)
        .min(command.frame_count as usize)
        .min(output_length as usize / (4 * channels));
    let kept = &pcm[first * channels..(first + frames) * channels];
    let bytes = frames * channels * 4;
    if bytes > 0 {
        // SAFETY: `output` is non-null and holds at least `bytes <= output_length` bytes;
        // writing raw bytes avoids requiring 4-byte alignment on the title's `*mut u8`.
        let out = unsafe { std::slice::from_raw_parts_mut(output, bytes) };
        if options & DEINTERLEAVED_OUTPUT != 0 && channels == 2 {
            let (left, right) = out.split_at_mut(frames * 4);
            let (left, _) = left.as_chunks_mut::<4>();
            let (right, _) = right.as_chunks_mut::<4>();
            for (i, frame) in kept.as_chunks::<2>().0.iter().enumerate() {
                left[i] = frame[0].to_le_bytes();
                right[i] = frame[1].to_le_bytes();
            }
        } else {
            for (dst, &sample) in out.as_chunks_mut::<4>().0.iter_mut().zip(kept) {
                *dst = sample.to_le_bytes();
            }
        }
    }
    result.frames = frames as u32;
    result.output_length = bytes as u32;
}

pub extern "system" fn XApuDequeueResult(handle: *mut Connection, out: *mut ApuResult) -> HRESULT {
    if handle.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XApuConnect`.
    let mut state = lock(&unsafe { &*handle }.shared);
    // The first command's result, once it is done: the results come in the
    // commands' order.
    if !state.results.front().is_some_and(|slot| slot.done) {
        if !state.results.is_empty() {
            BESIDE[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return PENDING_RESULTS;
    }
    let Some(Slot { result, .. }) = state.results.pop_front() else {
        return PENDING_RESULTS;
    };
    state.first += 1;
    let stream = result.id.stream as usize;
    state.queued[stream] -= 1;
    state.dequeued = state.dequeued.wrapping_add(1);
    // SAFETY: the title passes room for one result.
    unsafe { out.write_unaligned(result) };
    S_OK
}

pub extern "system" fn XApuGetResultCount(handle: *mut Connection, total: *mut u32) -> u32 {
    if handle.is_null() {
        return 0;
    }
    // SAFETY: a connection from `XApuConnect`.
    let state = lock(&unsafe { &*handle }.shared);
    if !total.is_null() {
        // SAFETY: optional out parameter.
        unsafe { total.write(state.dequeued) };
    }
    // Those that can be dequeued now.
    state.results.iter().take_while(|slot| slot.done).count() as u32
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "apu",
        dlls: &["xapu.dll"],
        exports: vec![
            hle_export!(XApuConnect),
            hle_export!(XApuDisconnect),
            hle_export!(XApuEnqueueCommand),
            hle_export!(XApuDequeueResult),
            hle_export!(XApuGetResultCount),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opus_pure::{Application, OpusEncoder};

    thread_local! {
        /// What [`threads_asked`] says to the test that runs on this thread
        /// (none: each command as it is queued).
        pub(super) static THREADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn decodes_beside_the_title_in_the_commands_order() {
        THREADS.with(|t| t.set(2));
        let input = ConnectInput {
            process: DECODE_OPUS,
            streams: 8,
            commands_per_stream: 4,
            memory: 0x4_0000,
            frames_per_output: 0,
            options: RESULT_EVENT,
        };
        let mut output = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
        let mut handle = std::ptr::null_mut();
        assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
        let base = output.memory.cast::<u8>();
        let tone: Vec<f32> = (0..960 * 2).map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();
        const STREAMS: u32 = 4;
        const PACKETS: u32 = 3;
        for stream in 0..STREAMS {
            let activate = Activate {
                id: id(ACTIVATE, stream),
                channels: 2,
                init_length: 0,
                init: std::ptr::null(),
                start_pitch: 1.0,
                processing_length: 0,
                processing: std::ptr::null_mut(),
            };
            assert_eq!(XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()), S_OK);
        }
        // Every result so far is dequeued before more is queued: four commands a stream at the most.
        let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
        let mut next = |handle| {
            let began = std::time::Instant::now();
            loop {
                match XApuDequeueResult(handle, result.as_mut_ptr()) {
                    S_OK => break,
                    PENDING_RESULTS => assert!(began.elapsed().as_secs() < 20, "a result that never came"),
                    other => panic!("dequeue: {other:#x}"),
                }
                std::thread::yield_now();
            }
            // SAFETY: written by the dequeue that answered S_OK.
            unsafe { result.assume_init() }
        };
        for stream in 0..STREAMS {
            let done = next(handle);
            let (kind, of, error) = (done.id.kind, done.id.stream, done.error);
            assert_eq!((kind, of, error), (ACTIVATE, stream, S_OK));
        }
        for packet_number in 0..PACKETS {
            for stream in 0..STREAMS {
                let at = base.wrapping_add((stream * PACKETS + packet_number) as usize * 0x800);
                // SAFETY: inside the connection memory.
                unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), at, n) };
                let mut process = Process {
                    id: id(PROCESS, stream),
                    pitch_ramp: 0.0,
                    target_pitch: 1.0,
                    first_frame: 0,
                    frame_count: 960,
                    input_length: n as u32,
                    input: at,
                    output_length: 960 * 8,
                    output: base.wrapping_add(0x1_0000 + (stream * PACKETS + packet_number) as usize * 0x2000),
                };
                process.id.sequence = packet_number;
                // The last one of all asks for the event.
                process.id.options = u32::from(packet_number + 1 == PACKETS && stream + 1 == STREAMS) * SIGNAL;
                assert_eq!(XApuEnqueueCommand(handle, (&raw const process).cast(), std::ptr::null_mut()), S_OK);
            }
        }
        // The event tells that every result up to the one that asked for it can be dequeued.
        // SAFETY: the connection's event.
        let waited = unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(output.result_event, 20_000) };
        assert_eq!(waited, 0, "the result event");
        assert_eq!(XApuGetResultCount(handle, std::ptr::null_mut()), STREAMS * PACKETS);
        for packet_number in 0..PACKETS {
            for stream in 0..STREAMS {
                let done = next(handle);
                let (kind, of, sequence, error, frames) = (done.id.kind, done.id.stream, done.id.sequence, done.error, done.frames);
                assert_eq!((kind, of, sequence, error, frames), (PROCESS, stream, packet_number, S_OK, 960));
                // SAFETY: the decoder wrote 960 stereo frames there.
                let pcm = unsafe { std::slice::from_raw_parts(done.output.cast::<f32>(), 1920) };
                let energy: f32 = pcm.iter().map(|s| s * s).sum::<f32>() / 1920.0;
                assert!(energy > 0.01, "stream {stream} packet {packet_number}: energy {energy}");
            }
        }
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), PENDING_RESULTS);
        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    fn id(kind: u32, stream: u32) -> CommandId {
        CommandId {
            kind,
            stream,
            sequence: 7,
            options: 0,
            context: 0x1234,
        }
    }

    #[test]
    fn decodes_opus_as_the_title_drives_it() {
        assert_eq!(size_of::<ApuResult>(), 0x50);
        // 256 mono/stereo streams, two commands each, as the title connects.
        let input = ConnectInput {
            process: DECODE_OPUS,
            streams: 256,
            commands_per_stream: 2,
            memory: 0x10_4000,
            frames_per_output: 0,
            options: 1,
        };
        let mut output = ConnectOutput {
            memory: std::ptr::null_mut(),
            result_event: std::ptr::null_mut(),
        };
        let mut handle = std::ptr::null_mut();
        assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
        let base = output.memory.cast::<u8>();

        let activate = Activate {
            id: id(ACTIVATE, 3),
            channels: 2,
            init_length: 0,
            init: std::ptr::null(),
            start_pitch: 1.0,
            processing_length: 0,
            processing: std::ptr::null_mut(),
        };
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()),
            S_OK
        );

        // A 20 ms stereo packet of a 440 Hz tone.
        let tone: Vec<f32> = (0..960 * 2)
            .map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();
        // SAFETY: inside the connection memory.
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
        let process = Process {
            id: id(PROCESS, 3),
            pitch_ramp: 0.0,
            target_pitch: 1.0,
            first_frame: 0,
            frame_count: 960,
            input_length: n as u32,
            input: base,
            output_length: 0xf00 * 2,
            output: base.wrapping_add(0x14000),
        };
        let mut total = 0;
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const process).cast(), &mut total),
            S_OK
        );
        assert_eq!(total, 2);
        // Two results queued for stream 3: its queue is full.
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const process).cast(), &mut total),
            QUEUE_FULL
        );
        assert_eq!(XApuGetResultCount(handle, std::ptr::null_mut()), 2);

        let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        let first = unsafe { result.assume_init() };
        let (kind, error, context) = (first.id.kind, first.error, first.id.context);
        assert_eq!((kind, error, context), (ACTIVATE, S_OK, 0x1234));
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        let decoded = unsafe { result.assume_init() };
        let (kind, error, frames, length) = (
            decoded.id.kind,
            decoded.error,
            decoded.frames,
            decoded.output_length,
        );
        assert_eq!((kind, error, frames, length), (PROCESS, S_OK, 960, 960 * 8));
        // SAFETY: the decoder wrote 960 stereo frames there.
        let pcm =
            unsafe { std::slice::from_raw_parts(base.wrapping_add(0x14000).cast::<f32>(), 1920) };
        let energy: f32 = pcm.iter().map(|s| s * s).sum::<f32>() / 1920.0;
        assert!(energy > 0.01, "decoded a tone, energy {energy}");
        assert_eq!(
            XApuDequeueResult(handle, result.as_mut_ptr()),
            PENDING_RESULTS
        );
        let mut dequeued = 0;
        assert_eq!(XApuGetResultCount(handle, &mut dequeued), 0);
        assert_eq!(dequeued, 2);

        // A process on a stream that was never activated fails in its result.
        let mut stray = process;
        stray.id.stream = 4;
        assert_eq!(
            XApuEnqueueCommand(handle, (&raw const stray).cast(), &mut total),
            S_OK
        );
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        // SAFETY: written above.
        let error = unsafe { result.assume_init() }.error;
        assert_eq!(error, INVALID_STREAM);
        assert_eq!(XApuDisconnect(handle), S_OK);
    }

    #[test]
    fn decodes_into_unaligned_output_interleaved_and_deinterleaved() {
        let tone: Vec<f32> = (0..960 * 2)
            .map(|i| {
                let phase = (i / 2) as f32 * std::f32::consts::TAU / 48_000.0;
                if i % 2 == 0 {
                    (phase * 440.0).sin() * 0.5
                } else {
                    (phase * 880.0).sin() * 0.25
                }
            })
            .collect();
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let mut packet = [0u8; 1500];
        let n = encoder.encode(&tone, 960, &mut packet).unwrap();

        for (options, deinterleaved) in [(0u32, false), (DEINTERLEAVED_OUTPUT, true)] {
            let input = ConnectInput {
                process: DECODE_OPUS,
                streams: 4,
                commands_per_stream: 4,
                memory: 0x4_0000,
                frames_per_output: 0,
                options,
            };
            let mut output = ConnectOutput {
                memory: std::ptr::null_mut(),
                result_event: std::ptr::null_mut(),
            };
            let mut handle = std::ptr::null_mut();
            assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
            let base = output.memory.cast::<u8>();

            // Invalid channel counts fail cleanly without activating the stream.
            for bad_channels in [0u32, 3, u32::MAX] {
                let bad = Activate {
                    id: id(ACTIVATE, 0),
                    channels: bad_channels,
                    init_length: 0,
                    init: std::ptr::null(),
                    start_pitch: 1.0,
                    processing_length: 0,
                    processing: std::ptr::null_mut(),
                };
                assert_eq!(
                    XApuEnqueueCommand(handle, (&raw const bad).cast(), std::ptr::null_mut()),
                    S_OK
                );
                let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
                assert_eq!(XApuDequeueResult(handle, res.as_mut_ptr()), S_OK);
                // SAFETY: written by `XApuDequeueResult`.
                let err = unsafe { res.assume_init() }.error;
                assert_eq!(err, E_INVALIDARG, "channels={bad_channels}");
            }

            // Activate two identical stereo decoders so aligned and unaligned outputs match bit-for-bit.
            for stream in [0u32, 1] {
                let activate = Activate {
                    id: id(ACTIVATE, stream),
                    channels: 2,
                    init_length: 0,
                    init: std::ptr::null(),
                    start_pitch: 1.0,
                    processing_length: 0,
                    processing: std::ptr::null_mut(),
                };
                assert_eq!(
                    XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()),
                    S_OK
                );
                let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
                assert_eq!(XApuDequeueResult(handle, res.as_mut_ptr()), S_OK);
                // SAFETY: written by `XApuDequeueResult`.
                let err = unsafe { res.assume_init() }.error;
                assert_eq!(err, S_OK);
            }

            // SAFETY: inside the connection memory.
            unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
            let aligned_out = base.wrapping_add(0x10000);
            let unaligned_out = base.wrapping_add(0x20001); // 1 mod 4: misaligned for f32

            for (stream, out_ptr, frame_count) in [
                (0u32, aligned_out, 960u32),
                (1u32, unaligned_out, 960u32),
                (1u32, base.wrapping_add(0x30003), 0u32), // zero frames at misaligned ptr
            ] {
                let proc_cmd = Process {
                    id: id(PROCESS, stream),
                    pitch_ramp: 0.0,
                    target_pitch: 1.0,
                    first_frame: 0,
                    frame_count,
                    input_length: n as u32,
                    input: base,
                    output_length: 960 * 8,
                    output: out_ptr,
                };
                assert_eq!(
                    XApuEnqueueCommand(handle, (&raw const proc_cmd).cast(), std::ptr::null_mut()),
                    S_OK
                );
                let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
                assert_eq!(XApuDequeueResult(handle, res.as_mut_ptr()), S_OK);
                // SAFETY: written by `XApuDequeueResult`.
                let decoded = unsafe { res.assume_init() };
                let (err, frames, len) = (decoded.error, decoded.frames, decoded.output_length);
                assert_eq!((err, frames, len), (S_OK, frame_count, frame_count * 8));
            }

            // SAFETY: both output regions are inside connection memory and hold 960 * 8 bytes.
            let (aligned_bytes, unaligned_bytes) = unsafe {
                (
                    std::slice::from_raw_parts(aligned_out, 960 * 8),
                    std::slice::from_raw_parts(unaligned_out, 960 * 8),
                )
            };
            assert_eq!(
                unaligned_bytes, aligned_bytes,
                "unaligned output must match aligned output (deinterleaved={deinterleaved})"
            );
            let samples: Vec<f32> = unaligned_bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            let energy: f32 = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
            assert!(
                energy > 0.01,
                "expected decoded tone (deinterleaved={deinterleaved}), energy={energy}"
            );
            assert_eq!(XApuDisconnect(handle), S_OK);
        }
    }
}

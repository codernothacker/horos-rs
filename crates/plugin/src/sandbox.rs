//! The closed room in which a plug-in runs: a module, its memory, and the functions of
//! [`HOST`]. There is no other door.

use crate::input::ImageInfo;
use crate::run::{Control, Ended, Images};
use crate::{INTERFACE, Manifest, Output, check, output};
use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use wasmi::errors::{HostError, LimiterError};
use wasmi::{
    Caller, Config, EnforcedLimits, Engine, Extern, ExternType, Linker, Memory, ResourceLimiter,
    Store, TrapCode, TypedResumableCall, ValType,
};

/// The module that a plug-in imports its functions from. A later interface has another name.
pub const HOST: &str = "viewer_v1";

/// Name, and how many numbers it takes. All are `i32`, except the `f64` of `progress`.
const FUNCTIONS: [(&str, &[ValType], &[ValType]); 7] = {
    use ValType::{F64, I32};
    [
        ("input_length", &[], &[I32]),
        ("input_read", &[I32], &[]),
        ("frame_read", &[I32, I32, I32], &[]),
        ("mask_read", &[I32, I32, I32], &[]),
        ("frame_write", &[I32, I32, I32], &[]),
        ("output", &[I32, I32], &[]),
        ("progress", &[F64], &[]),
    ]
};
/// Its own way to end: a text for the user.
const FAIL: (&str, &[ValType], &[ValType]) = ("fail", &[ValType::I32, ValType::I32], &[]);

/// Steps between two looks at the clock, some milliseconds.
const SLICE: u64 = 10_000_000;
/// Images that are kept for a plug-in that reads the same ones again.
const KEPT: usize = 8;
const PAGE: u64 = 1 << 16;
const TABLE: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ModuleError {
    #[error("module.wasm is not usable: {0}")]
    Unusable(String),
    #[error(
        "it asks for {0}, which a plug-in does not get here. It may have been made for another \
         program"
    )]
    Import(String),
    #[error(
        "it was made for version {0} of the plug-in interface, and this program has {INTERFACE}"
    )]
    Version(String),
    #[error("module.wasm has no function `run` without parameters")]
    NoRun,
    #[error("module.wasm does not export its memory")]
    NoMemory,
    #[error("module.wasm begins with more memory than its manifest says")]
    Memory,
}

/// Checked and translated.
#[derive(Clone)]
pub struct Module(wasmi::Module);

impl Module {
    pub fn new(wasm: &[u8], manifest: &Manifest) -> Result<Self, ModuleError> {
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .allow_start_fn(false)
            .ignore_custom_sections(true)
            .enforced_limits(EnforcedLimits::strict())
            .set_max_recursion_depth(2000)
            .set_max_stack_height(8 << 20)
            .wasm_multi_memory(false)
            .wasm_custom_page_sizes(false)
            .wasm_tail_call(false);
        if !wasm.starts_with(b"\0asm") {
            return Err(ModuleError::Unusable("it is no WebAssembly".into()));
        }
        let engine = Engine::new(&config);
        let module = wasmi::Module::new(&engine, wasm).map_err(|e| {
            let text = e.to_string();
            let text = match text.to_lowercase().contains("simd") {
                true => "it uses SIMD instructions, which are not possible here".into(),
                false => check::clean(&text, 200),
            };
            ModuleError::Unusable(text)
        })?;
        for import in module.imports() {
            let (from, name) = (import.module(), import.name());
            if let Some(version) = from.strip_prefix("viewer_v").filter(|_| from != HOST) {
                return Err(ModuleError::Version(check::clean(version, 10)));
            }
            let known = FUNCTIONS.iter().chain([&FAIL]).find(|f| f.0 == name);
            let same = known.filter(|f| match import.ty() {
                ExternType::Func(ty) => ty.params() == f.1 && ty.results() == f.2,
                _ => false,
            });
            if from != HOST || same.is_none() {
                let name = check::clean(&format!("{from}.{name}"), 80);
                return Err(ModuleError::Import(name));
            }
        }
        match module.get_export("run") {
            Some(ExternType::Func(ty)) if ty.params().is_empty() && ty.results().is_empty() => {}
            _ => return Err(ModuleError::NoRun),
        }
        match module.get_export("memory") {
            Some(ExternType::Memory(ty)) => {
                if ty.minimum() * PAGE > u64::from(manifest.memory_mb) << 20 {
                    return Err(ModuleError::Memory);
                }
            }
            _ => return Err(ModuleError::NoMemory),
        }
        Ok(Self(module))
    }
}

/// What one instance has to do.
pub(crate) struct Part {
    /// The input as JSON, with its own images to write.
    pub json: Vec<u8>,
    pub infos: Arc<Vec<ImageInfo>>,
    /// The image and size of each ROI.
    pub rois: Arc<Vec<usize>>,
    pub write: [usize; 2],
    pub images: Arc<dyn Images>,
    pub control: Arc<Control>,
    /// Which part of the work, for the progress.
    pub number: usize,
    pub manifest: Arc<Manifest>,
    pub memory: usize,
    /// The same one for all parts.
    pub clock: Arc<Clock>,
}

/// The time of a run, however many parts it has.
pub(crate) struct Clock {
    seconds: u32,
    time: Mutex<Time>,
}

struct Time {
    end: Instant,
    /// Images that were read before.
    seen: Vec<bool>,
    /// Threads that read or write an image, and since when there is one.
    busy: usize,
    since: Instant,
}

impl Clock {
    pub fn new(seconds: u32, images: usize) -> Self {
        let now = Instant::now();
        let time = Mutex::new(Time {
            end: now + Duration::from_secs(u64::from(seconds)),
            seen: vec![false; images],
            busy: 0,
            since: now,
        });
        Self { seconds, time }
    }

    fn lock(&self) -> MutexGuard<'_, Time> {
        self.time.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_over(&self) -> bool {
        let now = Instant::now();
        let time = self.lock();
        let stands = if time.busy > 0 {
            now - time.since
        } else {
            Duration::ZERO
        };
        now >= time.end + stands
    }

    /// Work of the program, which is not the plug-in's fault. The time stands still while there
    /// is any, once for all threads.
    fn aside<T>(&self, work: impl FnOnce() -> T) -> T {
        let mut time = self.lock();
        if time.busy == 0 {
            time.since = Instant::now();
        }
        time.busy += 1;
        drop(time);
        let out = work();
        let mut time = self.lock();
        time.busy -= 1;
        if time.busy == 0 {
            let took = time.since.elapsed();
            time.end += took;
        }
        out
    }

    /// Whether it is the first time.
    fn is_new(&self, image: usize) -> bool {
        !std::mem::replace(&mut self.lock().seen[image], true)
    }
}

struct State {
    part: Part,
    kept: VecDeque<(usize, Arc<[f32]>)>,
    written: Vec<bool>,
    output: Option<Output>,
    memory: Meter,
    /// Why the run was ended from inside a function of the host.
    ended: Option<Ended>,
}

struct Meter {
    most: usize,
    refused: bool,
}

impl ResourceLimiter for Meter {
    fn memory_growing(
        &mut self,
        _: usize,
        desired: usize,
        _: Option<usize>,
    ) -> Result<bool, LimiterError> {
        let fits = desired <= self.most;
        self.refused |= !fits;
        Ok(fits)
    }

    fn table_growing(
        &mut self,
        _: usize,
        desired: usize,
        _: Option<usize>,
    ) -> Result<bool, LimiterError> {
        Ok(desired <= TABLE)
    }

    fn instances(&self) -> usize {
        1
    }

    fn tables(&self) -> usize {
        10
    }

    fn memories(&self) -> usize {
        1
    }
}

/// The reason is in the state.
#[derive(Debug)]
struct Stop;

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("ended by the program")
    }
}

impl HostError for Stop {}

type Host<'a> = Caller<'a, State>;
type Answer<T = ()> = Result<T, wasmi::Error>;

impl State {
    fn stop<T>(&mut self, why: Ended) -> Answer<T> {
        self.ended.get_or_insert(why);
        Err(wasmi::Error::host(Stop))
    }

    fn wrong<T>(&mut self, why: String) -> Answer<T> {
        self.stop(Ended::Wrong(why))
    }

    /// Whether it is time to end. Every function of the host begins with it, because a loop
    /// of them uses few steps.
    fn check(&self) -> Option<Ended> {
        if self.part.control.cancel.load(Ordering::Relaxed) {
            return Some(Ended::Cancelled);
        }
        let clock = &self.part.clock;
        clock.is_over().then_some(Ended::TooLong(clock.seconds))
    }

    fn values(&mut self, image: usize) -> Answer<Arc<[f32]>> {
        if let Some((_, values)) = self.kept.iter().find(|k| k.0 == image) {
            return Ok(Arc::clone(values));
        }
        let read = || self.part.images.read(image);
        // Only the first time, or a plug-in could go on for ever by reading.
        let read = match self.part.clock.is_new(image) {
            true => self.part.clock.aside(read),
            false => read(),
        };
        let values = match read {
            Ok(values) => values,
            Err(e) => return self.stop(Ended::Unreadable(e)),
        };
        if values.len() != self.part.infos[image].pixels() {
            let why = format!("Image {} has not the size that it said.", image + 1);
            return self.stop(Ended::Unreadable(why));
        }
        if self.kept.len() >= KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back((image, Arc::clone(&values)));
        Ok(values)
    }
}

/// The memory of the plug-in from `at`, so many bytes, and the state.
fn memory<'a>(
    caller: &'a mut Host,
    at: i32,
    bytes: usize,
) -> Answer<(&'a mut [u8], &'a mut State)> {
    if let Some(why) = caller.data().check() {
        return caller.data_mut().stop(why);
    }
    let memory = caller.get_export("memory").and_then(Extern::into_memory);
    let Some(memory) = memory else {
        return caller.data_mut().wrong("it has no memory".into());
    };
    let memory: Memory = memory;
    let start = at as u32 as usize;
    let end = start.checked_add(bytes);
    if end.is_none_or(|end| end > memory.data_size(&*caller)) {
        let why = "it pointed outside its own memory".into();
        return caller.data_mut().wrong(why);
    }
    let (data, state) = memory.data_and_store_mut(caller);
    Ok((&mut data[start..start + bytes], state))
}

fn input_length(mut caller: Host) -> Answer<i32> {
    let (_, state) = memory(&mut caller, 0, 0)?;
    // Far below the limit of i32: see `run`.
    Ok(state.part.json.len() as i32)
}

fn input_read(mut caller: Host, to: i32) -> Answer {
    let bytes = caller.data().part.json.len();
    let (to, state) = memory(&mut caller, to, bytes)?;
    to.copy_from_slice(&state.part.json);
    Ok(())
}

fn frame_read(mut caller: Host, image: i32, to: i32, count: i32) -> Answer {
    let (n, count) = (image as u32 as usize, count as u32 as usize);
    let state = caller.data_mut();
    let Some(info) = state.part.infos.get(n) else {
        return state.wrong(format!(
            "it asked for image {}, which does not exist",
            n + 1
        ));
    };
    if info.colour {
        return state.wrong(format!(
            "it asked for the values of image {}, which is in colour",
            n + 1
        ));
    }
    if info.count() != count {
        let why = format!("it asked for image {} with a wrong size", n + 1);
        return state.wrong(why);
    }
    // First, so that a wrong place or a stop costs no reading.
    memory(&mut caller, to, count * 4)?;
    let values = caller.data_mut().values(n)?;
    let (to, _) = memory(&mut caller, to, count * 4)?;
    for (to, v) in to.as_chunks_mut::<4>().0.iter_mut().zip(values.iter()) {
        to.copy_from_slice(&v.to_le_bytes());
    }
    Ok(())
}

fn mask_read(mut caller: Host, roi: i32, to: i32, count: i32) -> Answer {
    let (n, count) = (roi as u32 as usize, count as u32 as usize);
    let state = caller.data_mut();
    let Some(image) = state.part.rois.get(n) else {
        return state.wrong(format!("it asked for ROI {}, which does not exist", n + 1));
    };
    if state.part.infos[*image].pixels() != count {
        return state.wrong(format!("it asked for ROI {} with a wrong size", n + 1));
    }
    memory(&mut caller, to, count)?;
    let mask = caller.data().part.images.mask(n);
    let Some(mask) = mask.filter(|m| m.len() == count) else {
        let why = format!("it asked for the pixels of ROI {}, which has none", n + 1);
        return caller.data_mut().wrong(why);
    };
    let (to, _) = memory(&mut caller, to, count)?;
    to.copy_from_slice(&mask);
    Ok(())
}

fn frame_write(mut caller: Host, image: i32, from: i32, count: i32) -> Answer {
    let (n, count) = (image as u32 as usize, count as u32 as usize);
    let state = caller.data_mut();
    let [first, end] = state.part.write;
    if !(first..end).contains(&n) {
        let why = format!(
            "it wrote image {}, which was not asked for",
            n.saturating_add(1)
        );
        return state.wrong(why);
    }
    if state.written[n - first] {
        return state.wrong(format!("it wrote image {} twice", n + 1));
    }
    if state.part.infos[n].pixels() != count {
        return state.wrong(format!("it wrote image {} with a wrong size", n + 1));
    }
    let (from, state) = memory(&mut caller, from, count * 4)?;
    let values = from.as_chunks::<4>().0.iter();
    let values: Vec<f32> = values.map(|b| f32::from_le_bytes(*b)).collect();
    if let Some(at) = values.iter().position(|v| !v.is_finite()) {
        let why = format!("pixel {at} of its image {} is not a finite number", n + 1);
        return state.wrong(why);
    }
    state.written[n - first] = true;
    let done = state.written.iter().filter(|w| **w).count() as f32;
    let (control, number) = (Arc::clone(&state.part.control), state.part.number);
    control.report(number, done / state.written.len() as f32);
    let kept = state
        .part
        .clock
        .aside(|| state.part.images.write(n, values));
    match kept {
        Ok(()) => Ok(()),
        Err(e) => state.stop(Ended::Unwritable(e)),
    }
}

fn output(mut caller: Host, from: i32, length: i32) -> Answer {
    let length = length as u32 as usize;
    if length > output::LONGEST {
        let why = "its result is too long".into();
        return caller.data_mut().wrong(why);
    }
    let (json, state) = memory(&mut caller, from, length)?;
    if state.output.is_some() {
        return state.wrong("it gave its result twice".into());
    }
    match Output::read(json, &state.part.manifest, &state.part.infos) {
        Ok(output) => state.output = Some(output),
        Err(e) => return state.wrong(e.0),
    }
    Ok(())
}

fn progress(mut caller: Host, part: f64) -> Answer {
    let (_, state) = memory(&mut caller, 0, 0)?;
    if part.is_finite() {
        let part = part.clamp(0.0, 1.0) as f32;
        state.part.control.report(state.part.number, part);
    }
    Ok(())
}

fn fail(mut caller: Host, from: i32, length: i32) -> Answer {
    let length = (length as u32 as usize).min(4000);
    let (text, state) = memory(&mut caller, from, length)?;
    let text = check::clean_lines(&String::from_utf8_lossy(text), 500);
    state.stop(Ended::Said(text))
}

fn linker(engine: &Engine) -> Result<Linker<State>, wasmi::Error> {
    let mut linker = Linker::new(engine);
    linker.func_wrap(HOST, "input_length", input_length)?;
    linker.func_wrap(HOST, "input_read", input_read)?;
    linker.func_wrap(HOST, "frame_read", frame_read)?;
    linker.func_wrap(HOST, "mask_read", mask_read)?;
    linker.func_wrap(HOST, "frame_write", frame_write)?;
    linker.func_wrap(HOST, "output", output)?;
    linker.func_wrap(HOST, "progress", progress)?;
    linker.func_wrap(HOST, "fail", fail)?;
    Ok(linker)
}

/// Runs one instance to its end, on this thread.
pub(crate) fn part(module: &Module, part: Part) -> Result<Output, Ended> {
    let engine = module.0.engine();
    let [first, end] = part.write;
    let state = State {
        kept: VecDeque::new(),
        written: vec![false; end - first],
        output: None,
        memory: Meter {
            most: part.memory,
            refused: false,
        },
        ended: None,
        part,
    };
    let mut store = Store::new(engine, state);
    store.limiter(|state| &mut state.memory);
    match go(module, engine, &mut store) {
        Ok(()) => {}
        Err(e) => return Err(why(&mut store, &e)),
    }
    let state = store.into_data();
    if let Some(n) = state.written.iter().position(|w| !w) {
        let why = format!("it did not write image {}", first + n + 1);
        return Err(Ended::Wrong(why));
    }
    Ok(state.output.unwrap_or_default())
}

fn go(module: &Module, engine: &Engine, store: &mut Store<State>) -> Result<(), wasmi::Error> {
    store.set_fuel(SLICE)?;
    let instance = linker(engine)?.instantiate_and_start(&mut *store, &module.0)?;
    let run = instance.get_typed_func::<(), ()>(&*store, "run")?;
    let mut call = run.call_resumable(&mut *store, ())?;
    loop {
        match call {
            TypedResumableCall::Finished(()) => return Ok(()),
            TypedResumableCall::HostTrap(_) => return Err(wasmi::Error::host(Stop)),
            TypedResumableCall::OutOfFuel(paused) => {
                if let Some(why) = store.data().check() {
                    return store.data_mut().stop(why);
                }
                // One step can cost more than a slice, such as filling much memory.
                store.set_fuel(paused.required_fuel().saturating_add(SLICE))?;
                call = paused.resume(&mut *store)?;
            }
        }
    }
}

fn why(store: &mut Store<State>, e: &wasmi::Error) -> Ended {
    let state = store.data_mut();
    if let Some(why) = state.ended.take() {
        return why;
    }
    // A program that gets no memory ends itself, which looks like any other end.
    if state.memory.refused {
        return Ended::Memory(state.part.memory >> 20);
    }
    Ended::Broken(match e.as_trap_code() {
        Some(TrapCode::UnreachableCodeReached) => "it gave up",
        Some(TrapCode::MemoryOutOfBounds) => "it left its memory",
        Some(TrapCode::TableOutOfBounds | TrapCode::IndirectCallToNull) => {
            "it called a function that does not exist"
        }
        Some(TrapCode::BadSignature) => "it called a function in a wrong way",
        Some(TrapCode::IntegerDivisionByZero) => "it divided by zero",
        Some(TrapCode::IntegerOverflow | TrapCode::BadConversionToInteger) => {
            "a number was too large for it"
        }
        Some(TrapCode::StackOverflow) => "its functions called each other too often",
        Some(TrapCode::GrowthOperationLimited | TrapCode::OutOfSystemMemory) => {
            return Ended::Memory(state.part.memory >> 20);
        }
        _ => "it could not be started",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All parts of a run have one clock, which stands still while images are read, and that
    /// once however many threads read.
    #[test]
    fn the_time_is_for_the_whole_run() {
        let clock = Clock::new(1, 2);
        let end = clock.lock().end;
        assert!(clock.is_new(1) && !clock.is_new(1) && clock.is_new(0));
        let work = || clock.aside(|| std::thread::sleep(Duration::from_millis(300)));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(work);
            }
        });
        let more = clock.lock().end - end;
        let range = Duration::from_millis(299)..Duration::from_millis(900);
        assert!(range.contains(&more), "{more:?}");
        assert!(!clock.is_over());
        // It is not over while something is read, and counts on from there.
        clock.aside(|| {
            std::thread::sleep(Duration::from_millis(1100));
            assert!(!clock.is_over());
        });
        assert!(!clock.is_over());
        std::thread::sleep(Duration::from_millis(1050));
        assert!(clock.is_over());
    }
}

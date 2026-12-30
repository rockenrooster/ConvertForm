//! Runs a batch: workers take the next file as soon as they finish one, so every core stays busy until the end; each
//! output is written under a temporary name and renamed into place only when complete; the window reads progress
//! from atomics without ever waiting on a worker.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::input::InputFile;
use crate::plan::{Action, Existing, Planned};
use crate::{Error, Result, util, win};

/// One file of a batch, with where its output goes.
#[derive(Clone, Debug)]
pub struct Job {
    pub input: InputFile,
    pub output: PathBuf,
    /// The output exists and the batch skips existing outputs.
    pub skip: bool,
    /// The output got a numbered or "(converted)" name.
    pub renamed: bool,
}

impl Job {
    pub fn from_plan(inputs: &[InputFile], planned: Vec<Planned>) -> Vec<Job> {
        planned
            .into_iter()
            .map(|p| Job { input: inputs[p.input].clone(), output: p.output, skip: p.action == Action::SkipExisting, renamed: p.renamed })
            .collect()
    }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Pending = 0,
    Running = 1,
    Done = 2,
    Skipped = 3,
    Failed = 4,
    Canceled = 5,
}

impl Status {
    fn from_u8(v: u8) -> Status {
        match v {
            1 => Status::Running,
            2 => Status::Done,
            3 => Status::Skipped,
            4 => Status::Failed,
            5 => Status::Canceled,
            _ => Status::Pending,
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Status::Done | Status::Skipped | Status::Failed | Status::Canceled)
    }
}

/// What a worker reports for one file.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// Something worth telling (an animation's first frame was used, damaged packets were skipped).
    pub note: Option<String>,
    /// The output holds what the original does, only coded anew: where it is not smaller, the original would do as well.
    pub original_will_do: bool,
    /// The output was given up on: it had grown past [Ctx::give_up_above].
    pub too_large: bool,
}

/// The state of a running batch, shared by the workers and the window.
pub struct Shared {
    pub jobs: Vec<Job>,
    status: Vec<AtomicU8>,
    fraction: Vec<AtomicU32>,
    out_size: Vec<AtomicU64>,
    messages: Mutex<HashMap<usize, String>>,
    pub done: AtomicUsize,
    pub failed: AtomicUsize,
    pub skipped: AtomicUsize,
    pub canceled_files: AtomicUsize,
    /// Input bytes of the files that finished one way or another (for MB/s).
    pub input_bytes_finished: AtomicU64,
    /// Input and output bytes of the files converted (for "saved").
    pub input_bytes_done: AtomicU64,
    pub output_bytes_done: AtomicU64,
    pub cancel: AtomicBool,
    pub paused: AtomicBool,
    pub running: AtomicUsize,
    started: Instant,
    ended: Mutex<Option<Instant>>,
    paused_total: Mutex<(Duration, Option<Instant>)>,
    created_dirs: Mutex<HashSet<PathBuf>>,
    /// Inputs by lower-case file name: an existing output may be one of them reached through another path.
    inputs_by_name: HashMap<String, Vec<usize>>,
    /// The order files are taken in: largest first, so the batch does not end with one big file running alone while
    /// the other cores wait (the list keeps its own order).
    order: Vec<usize>,
}

impl Shared {
    pub fn new(jobs: Vec<Job>) -> Arc<Shared> {
        let n = jobs.len();
        let mut inputs_by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, job) in jobs.iter().enumerate() {
            if let Some(name) = job.input.path.file_name() {
                inputs_by_name.entry(name.to_string_lossy().to_lowercase()).or_default().push(i);
            }
        }
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(jobs[i].input.size));
        Arc::new(Shared {
            order,
            jobs,
            status: (0..n).map(|_| AtomicU8::new(0)).collect(),
            fraction: (0..n).map(|_| AtomicU32::new(0)).collect(),
            out_size: (0..n).map(|_| AtomicU64::new(0)).collect(),
            messages: Mutex::new(HashMap::new()),
            done: AtomicUsize::new(0),
            failed: AtomicUsize::new(0),
            skipped: AtomicUsize::new(0),
            canceled_files: AtomicUsize::new(0),
            input_bytes_finished: AtomicU64::new(0),
            input_bytes_done: AtomicU64::new(0),
            output_bytes_done: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            running: AtomicUsize::new(0),
            started: Instant::now(),
            ended: Mutex::new(None),
            paused_total: Mutex::new((Duration::ZERO, None)),
            created_dirs: Mutex::new(HashSet::new()),
            inputs_by_name,
        })
    }

    pub fn total(&self) -> usize {
        self.jobs.len()
    }

    pub fn status(&self, index: usize) -> Status {
        self.status.get(index).map_or(Status::Pending, |s| Status::from_u8(s.load(Ordering::Relaxed)))
    }

    /// 0..1 for a running file.
    pub fn fraction(&self, index: usize) -> f32 {
        self.fraction.get(index).map_or(0.0, |f| f32::from_bits(f.load(Ordering::Relaxed)))
    }

    pub fn output_size(&self, index: usize) -> u64 {
        self.out_size.get(index).map_or(0, |s| s.load(Ordering::Relaxed))
    }

    pub fn message(&self, index: usize) -> Option<String> {
        self.messages.lock().ok().and_then(|m| m.get(&index).cloned())
    }

    /// Failures and notes so far, in list order.
    pub fn messages(&self) -> Vec<(usize, String)> {
        let mut all: Vec<(usize, String)> = self.messages.lock().map(|m| m.iter().map(|(k, v)| (*k, v.clone())).collect()).unwrap_or_default();
        all.sort_by_key(|(k, _)| *k);
        all
    }

    pub fn message_count(&self) -> usize {
        self.messages.lock().map_or(0, |m| m.len())
    }

    pub fn finished_count(&self) -> usize {
        self.done.load(Ordering::Relaxed) + self.failed.load(Ordering::Relaxed) + self.skipped.load(Ordering::Relaxed) + self.canceled_files.load(Ordering::Relaxed)
    }

    pub fn is_finished(&self) -> bool {
        self.ended.lock().is_ok_and(|e| e.is_some())
    }

    /// Time spent working (pauses excluded).
    pub fn elapsed(&self) -> Duration {
        let end = self.ended.lock().ok().and_then(|e| *e).unwrap_or_else(Instant::now);
        let paused = self.paused_total.lock().map(|p| p.0 + p.1.map_or(Duration::ZERO, |since| since.elapsed())).unwrap_or_default();
        end.saturating_duration_since(self.started).saturating_sub(paused)
    }

    /// Overall progress 0..1, counting running files by their own progress and weighting files by size.
    pub fn progress(&self) -> f64 {
        let total: u64 = self.jobs.iter().map(|j| j.input.size.max(1)).sum();
        if total == 0 {
            return 1.0;
        }
        let mut sum = 0.0f64;
        for (i, job) in self.jobs.iter().enumerate() {
            let weight = job.input.size.max(1) as f64;
            match self.status(i) {
                Status::Pending => {}
                Status::Running => sum += weight * self.fraction(i).clamp(0.0, 1.0) as f64,
                _ => sum += weight,
            }
        }
        (sum / total as f64).clamp(0.0, 1.0)
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.set_paused(false);
    }

    pub fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        let was = self.paused.swap(paused, Ordering::SeqCst);
        if let Ok(mut p) = self.paused_total.lock() {
            if paused && !was {
                p.1 = Some(Instant::now());
            } else if !paused && was {
                if let Some(since) = p.1.take() {
                    p.0 += since.elapsed();
                }
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    fn set_status(&self, index: usize, status: Status) {
        if let Some(s) = self.status.get(index) {
            s.store(status as u8, Ordering::Relaxed);
        }
    }

    fn set_message(&self, index: usize, message: String) {
        if let Ok(mut m) = self.messages.lock() {
            m.insert(index, message);
        }
    }

    fn finish(&self) {
        if let Ok(mut e) = self.ended.lock() {
            e.get_or_insert_with(Instant::now);
        }
        self.set_paused(false);
    }

    /// Makes an output's folder once per batch.
    fn ensure_dir(&self, output: &Path) -> Result<()> {
        let Some(dir) = output.parent() else { return Ok(()) };
        if self.created_dirs.lock().is_ok_and(|d| d.contains(dir)) {
            return Ok(());
        }
        std::fs::create_dir_all(dir).map_err(|e| Error::from(e).context(format!("Could not create {}", dir.display())))?;
        if let Ok(mut d) = self.created_dirs.lock() {
            d.insert(dir.to_path_buf());
        }
        Ok(())
    }

    /// True when the existing file at `output` is one of the batch's inputs, reached through another path.
    fn output_is_an_input(&self, output: &Path) -> bool {
        let Some(name) = output.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
        self.inputs_by_name.get(&name).is_some_and(|ids| ids.iter().any(|&i| win::same_file(&self.jobs[i].input.path, output)))
    }
}

/// What a worker can see and say while it converts one file.
pub struct Ctx<'a> {
    pub index: usize,
    shared: &'a Shared,
    /// How many threads this one file may use (more when few files are left).
    pub threads: u32,
    /// An output of the same content larger than this is not worth finishing ([RunOptions::only_smaller]).
    pub give_up_above: Option<u64>,
}

impl Ctx<'_> {
    pub fn set_fraction(&self, fraction: f64) {
        if let Some(f) = self.shared.fraction.get(self.index) {
            f.store((fraction.clamp(0.0, 1.0) as f32).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn canceled(&self) -> bool {
        self.shared.canceled()
    }

    /// Blocks while the batch is paused; false when it was canceled meanwhile.
    pub fn wait_while_paused(&self) -> bool {
        while self.shared.is_paused() && !self.shared.canceled() {
            std::thread::sleep(Duration::from_millis(100));
        }
        !self.shared.canceled()
    }

    pub fn shared(&self) -> &Shared {
        self.shared
    }
}

/// Settings every kind of batch shares.
#[derive(Clone, Copy, Debug)]
pub struct RunOptions {
    pub workers: usize,
    /// Give outputs the input's creation and modified times.
    pub keep_dates: bool,
    /// Threads the whole machine has: files left over spread their spare threads among the running files.
    pub cpu_threads: usize,
    /// The workers' thread priority (the window's thread stays normal).
    pub priority: win::Priority,
    /// Where the result is not smaller than the original, the original goes into the output folder instead.
    pub only_smaller: bool,
    pub existing: Existing,
}

/// How many files run at once when the count is automatic. With no more files than logical CPUs, one worker each.
/// Otherwise the count that finishes soonest when the batch is simulated from the files' sizes, taken largest first as
/// the workers take them: about one per logical CPU when the sizes vary (the small files fill the end), more when they
/// are alike, so the last round is not left to a handful of cores (40 equal files on 32 CPUs: one round of 40 sharing
/// the CPUs, rather than 32 and then 8). Measured: 40 equal PNGs to WebP 19% faster with 40 workers, 40 songs of
/// mixed lengths to MP3 4% faster with 32 than with 40. Extra workers only while free memory allows; `per_file` is a
/// generous guess at one file's peak.
pub fn auto_workers(sizes: &[u64], cpus: usize, per_file: u64) -> usize {
    let cpus = cpus.max(1);
    let files = sizes.len();
    if files <= cpus {
        return files.max(1);
    }
    let spare = (win::available_memory() / 2).saturating_sub((cpus as u64).saturating_mul(per_file));
    let extra = usize::try_from(spare / per_file.max(1)).unwrap_or(usize::MAX);
    let most = files.min(cpus * 2).min(cpus.saturating_add(extra));
    // In a big batch the end is a small part of the whole.
    if most <= cpus || files > 4096 {
        return cpus;
    }
    let mut work: Vec<f64> = sizes.iter().map(|&s| s.max(1) as f64).collect();
    work.sort_by(|a, b| b.total_cmp(a));
    let mut best = (simulate(&work, cpus, cpus), cpus);
    for workers in cpus + 1..=most {
        let time = simulate(&work, workers, cpus);
        // Only a clearly sooner end is worth more workers (and their memory).
        if time < best.0 * 0.995 {
            best = (time, workers);
        }
    }
    best.1
}

/// How long `work` (largest first) takes with `workers` threads on `cpus` logical CPUs: half of them cores, the other
/// half a core's second thread, worth about a quarter of a core. Running threads share the machine equally.
fn simulate(work: &[f64], workers: usize, cpus: usize) -> f64 {
    let cores = (cpus / 2).max(1) as f64;
    let throughput = |running: usize| {
        let k = running.min(cpus) as f64;
        k.min(cores) + 0.25 * (k - cores).max(0.0)
    };
    let mut queue = work.iter().copied();
    let mut running: Vec<f64> = queue.by_ref().take(workers).collect();
    let mut time = 0.0;
    while !running.is_empty() {
        let speed = throughput(running.len()) / running.len() as f64;
        let shortest = running.iter().copied().fold(f64::MAX, f64::min);
        time += shortest / speed;
        running.retain_mut(|w| {
            *w -= shortest;
            *w > shortest * 1e-9
        });
        while running.len() < workers {
            match queue.next() {
                Some(w) => running.push(w),
                None => break,
            }
        }
    }
    time
}

/// Converts every job with `workers` threads. `work` writes the output to the temporary path it is given; the
/// runner checks it, renames it into place and copies the input's dates. Returns when every worker is done.
pub fn run(shared: &Arc<Shared>, options: RunOptions, work: &(dyn Fn(&Job, &Path, &Ctx) -> Result<Outcome> + Sync)) {
    let next = AtomicUsize::new(0);
    let workers = options.workers.clamp(1, shared.total().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| worker(shared, &next, options, work));
        }
    });
    shared.finish();
}

/// Like [run], with the workers in a rayon pool of their own: SIMD resizing splits a big picture across the pool,
/// so idle threads near the end of a batch help the last files.
pub fn run_in_pool(shared: &Arc<Shared>, options: RunOptions, work: &(dyn Fn(&Job, &Path, &Ctx) -> Result<Outcome> + Sync)) {
    let workers = options.workers.clamp(1, shared.total().max(1));
    let pool = match rayon::ThreadPoolBuilder::new()
        .num_threads(options.workers.max(2))
        .thread_name(|i| format!("cf-image-{i}"))
        // Every thread of the pool, not only those that come to run a worker: the others help with resizing.
        .start_handler(move |_| win::set_current_thread_priority(options.priority))
        .build()
    {
        Ok(pool) => pool,
        Err(_) => return run(shared, options, work),
    };
    let next = AtomicUsize::new(0);
    pool.scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|_| worker(shared, &next, options, work));
        }
    });
    shared.finish();
}

fn worker(shared: &Shared, next: &AtomicUsize, options: RunOptions, work: &(dyn Fn(&Job, &Path, &Ctx) -> Result<Outcome> + Sync)) {
    win::set_current_thread_priority(options.priority);
    // Big buffers are reused from file to file; they go when the batch's threads end.
    cf_native::pool::keep_buffers();
    loop {
        if shared.canceled() {
            break;
        }
        while shared.is_paused() && !shared.canceled() {
            std::thread::sleep(Duration::from_millis(100));
        }
        let position = next.fetch_add(1, Ordering::Relaxed);
        if position >= shared.total() {
            break;
        }
        let index = shared.order[position];
        let job = &shared.jobs[index];
        let remaining = shared.total() - position;
        let threads = (options.cpu_threads / remaining.min(options.workers).max(1)).max(1) as u32;
        shared.running.fetch_add(1, Ordering::Relaxed);
        shared.set_status(index, Status::Running);
        let ctx = Ctx { index, shared, threads, give_up_above: options.only_smaller.then_some(job.input.size) };
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| one(job, &ctx, options, work))).unwrap_or_else(|panic| {
            let text = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default();
            crate::log::write(&format!("worker panic on {}: {text}", job.input.path.display()));
            let _ = std::fs::remove_file(util::temp_path_for(&job.output));
            Err(Error::msg(format!("Internal error: {text}")))
        });
        shared.running.fetch_sub(1, Ordering::Relaxed);
        shared.input_bytes_finished.fetch_add(job.input.size, Ordering::Relaxed);
        match result {
            Ok(Finished::Converted { bytes, note }) => {
                shared.out_size[index].store(bytes, Ordering::Relaxed);
                shared.input_bytes_done.fetch_add(job.input.size, Ordering::Relaxed);
                shared.output_bytes_done.fetch_add(bytes, Ordering::Relaxed);
                let note = match (note, job.renamed) {
                    (Some(n), true) => Some(format!("{n} Saved as {}.", file_name(&job.output))),
                    (Some(n), false) => Some(n),
                    (None, true) => Some(format!("Saved as {} (the plain name was taken).", file_name(&job.output))),
                    (None, false) => None,
                };
                if let Some(note) = note {
                    shared.set_message(index, note);
                }
                shared.set_status(index, Status::Done);
                shared.done.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Finished::Kept(note)) => {
                shared.out_size[index].store(job.input.size, Ordering::Relaxed);
                shared.input_bytes_done.fetch_add(job.input.size, Ordering::Relaxed);
                shared.output_bytes_done.fetch_add(job.input.size, Ordering::Relaxed);
                shared.set_message(index, note);
                shared.set_status(index, Status::Done);
                shared.done.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Finished::Skipped(reason)) => {
                shared.set_message(index, reason);
                shared.set_status(index, Status::Skipped);
                shared.skipped.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Finished::Canceled) => {
                shared.set_status(index, Status::Canceled);
                shared.canceled_files.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) => {
                shared.set_message(index, util::one_line(&error.message));
                shared.set_status(index, Status::Failed);
                shared.failed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

enum Finished {
    Converted { bytes: u64, note: Option<String> },
    /// The original was put into the output folder: the result would have been larger.
    Kept(String),
    Skipped(String),
    Canceled,
}

fn one(job: &Job, ctx: &Ctx, options: RunOptions, work: &(dyn Fn(&Job, &Path, &Ctx) -> Result<Outcome> + Sync)) -> Result<Finished> {
    let shared = ctx.shared;
    if job.skip {
        return Ok(Finished::Skipped("Skipped: the output exists already.".into()));
    }
    let times = win::file_times(&job.input.path);
    if times.is_none() && !job.input.path.exists() {
        return Err(Error::msg("The file is gone (moved, renamed or deleted since it was added)."));
    }
    // The planner compared path strings; this catches an input reached through another path (mapped drive or UNC,
    // subst, junction, link).
    if job.output.exists() && (win::same_file(&job.input.path, &job.output) || shared.output_is_an_input(&job.output)) {
        return Err(Error::msg("Skipped: the output path is an input file reached through another path. Choose a different output folder."));
    }
    shared.ensure_dir(&job.output)?;
    let temp = util::temp_path_for(&job.output);
    let _ = std::fs::remove_file(&temp);
    let result = work(job, &temp, ctx);
    if ctx.canceled() {
        let _ = std::fs::remove_file(&temp);
        return Ok(Finished::Canceled);
    }
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
    };
    if options.only_smaller && outcome.original_will_do && (outcome.too_large || std::fs::metadata(&temp).is_ok_and(|m| m.len() >= job.input.size)) {
        let _ = std::fs::remove_file(&temp);
        return keep_original(job, shared, options);
    }
    let bytes = match std::fs::metadata(&temp) {
        Ok(meta) if meta.len() > 0 => meta.len(),
        _ => {
            let _ = std::fs::remove_file(&temp);
            return Err(Error::msg("The conversion produced no output."));
        }
    };
    if options.keep_dates
        && let Some(times) = times
    {
        win::set_file_times(&temp, Some(times.created), Some(times.modified));
    }
    if let Err(error) = util::commit_temp(&temp, &job.output) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.context(format!("Could not save {}", job.output.display())));
    }
    Ok(Finished::Converted { bytes, note: outcome.note })
}

/// Copies the original into the output folder, under the output's name with its own extension. Nothing is written when
/// that is the original's own folder.
fn keep_original(job: &Job, shared: &Shared, options: RunOptions) -> Result<Finished> {
    let input = &job.input.path;
    let own_folder = matches!((input.parent(), job.output.parent()), (Some(a), Some(b)) if win::same_file(a, b));
    if own_folder {
        return Ok(Finished::Skipped("The result was larger than the original: nothing was written.".into()));
    }
    // One at a time, from finding a free name to having the file there: two workers must not find the same one.
    static COPYING: Mutex<()> = Mutex::new(());
    let _one = COPYING.lock().unwrap_or_else(|e| e.into_inner());
    let extension = input.extension().unwrap_or_default();
    let mut output = job.output.with_extension(extension);
    let taken = |path: &Path| path.exists() && (options.existing != Existing::Replace || shared.output_is_an_input(path));
    if options.existing == Existing::Skip && output.exists() {
        return Ok(Finished::Skipped("Skipped: the original is in the output folder already.".into()));
    }
    let stem = output.file_stem().unwrap_or_default().to_os_string();
    for n in 2.. {
        if !taken(&output) {
            break;
        }
        let mut name = stem.clone();
        name.push(format!(" ({n})"));
        output = job.output.with_file_name(name).with_added_extension(extension);
    }
    let temp = util::temp_path_for(&output);
    let copied = std::fs::copy(input, &temp).map_err(Error::from).and_then(|_| {
        if options.keep_dates
            && let Some(times) = win::file_times(input)
        {
            win::set_file_times(&temp, Some(times.created), Some(times.modified));
        }
        util::commit_temp(&temp, &output)
    });
    if let Err(error) = copied {
        let _ = std::fs::remove_file(&temp);
        return Err(error.context(format!("Could not save {}", output.display())));
    }
    Ok(Finished::Kept(format!("The result was larger, so the original was copied: {}.", file_name(&output))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Kind;

    #[test]
    fn automatic_workers_fill_whole_rounds() {
        let small = 1 << 20;
        let equal = |n: usize| vec![1000u64; n];
        assert_eq!(auto_workers(&[], 32, small), 1);
        assert_eq!(auto_workers(&equal(20), 32, small), 20);
        assert_eq!(auto_workers(&equal(40), 32, small), 40, "one round of 40 rather than 32 and 8");
        assert_eq!(auto_workers(&equal(64), 32, small), 32, "two full rounds");
        assert_eq!(auto_workers(&equal(100), 32, small), 34, "rounds of 34, 34 and 32");
        assert_eq!(auto_workers(&equal(40), 32, u64::MAX / 4), 32, "no extra workers without the memory for them");
        // Songs of mixed lengths: the short ones fill the end; more workers would slow the long ones.
        let songs: Vec<u64> = [430u64, 380, 350, 300, 280, 260, 240, 200, 150, 100].iter().flat_map(|&s| [s; 4]).collect();
        assert_eq!(auto_workers(&songs, 32, small), 32);
        assert_eq!(auto_workers(&equal(5000), 32, small), 32, "big batches skip the simulation");
    }

    fn jobs(dir: &Path, n: usize) -> Vec<Job> {
        (0..n)
            .map(|i| {
                let input = dir.join(format!("in{i}.txt"));
                std::fs::write(&input, format!("file {i}")).unwrap();
                Job {
                    input: InputFile { path: input, relative: PathBuf::from(format!("in{i}.txt")), size: 6, kind: Kind::Image },
                    output: dir.join("out").join(format!("out{i}.txt")),
                    skip: i == 3,
                    renamed: false,
                }
            })
            .collect()
    }

    #[test]
    fn a_batch_converts_skips_and_reports_failures() {
        let dir = std::env::temp_dir().join(format!("cf-batch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Shared::new(jobs(&dir, 8));
        let options = RunOptions { workers: 4, keep_dates: true, cpu_threads: 8, priority: win::Priority::BelowNormal, only_smaller: false, existing: Existing::Rename };
        run(&shared, options, &|job, temp, _ctx| {
            if job.input.path.ends_with("in5.txt") {
                return Err(Error::msg("bad\nfile"));
            }
            if job.input.path.ends_with("in6.txt") {
                panic!("boom");
            }
            std::fs::write(temp, std::fs::read(&job.input.path)?)?;
            Ok(Outcome::default())
        });
        assert!(shared.is_finished());
        assert_eq!(shared.done.load(Ordering::Relaxed), 5);
        assert_eq!(shared.skipped.load(Ordering::Relaxed), 1);
        assert_eq!(shared.failed.load(Ordering::Relaxed), 2);
        assert_eq!(shared.status(5), Status::Failed);
        assert_eq!(shared.message(5).as_deref(), Some("bad; file"));
        assert!(shared.message(6).unwrap().contains("boom"));
        assert_eq!(std::fs::read_to_string(dir.join("out").join("out0.txt")).unwrap(), "file 0");
        assert!(!dir.join("out").join("out5.txt").exists());
        assert!(!util::temp_path_for(&dir.join("out").join("out5.txt")).exists());
        let input_time = win::file_times(&dir.join("in0.txt")).unwrap();
        assert_eq!(win::file_times(&dir.join("out").join("out0.txt")).unwrap().modified, input_time.modified);
        assert!((shared.progress() - 1.0).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_original_is_kept_where_the_result_is_larger() {
        let dir = std::env::temp_dir().join(format!("cf-smaller-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("out")).unwrap();
        let job = |n: usize, output: PathBuf| {
            let path = dir.join(format!("in{n}.jpg"));
            std::fs::write(&path, vec![b'0' + n as u8; 10]).unwrap();
            Job { input: InputFile { path, relative: format!("in{n}.jpg").into(), size: 10, kind: Kind::Image }, output, skip: false, renamed: false }
        };
        std::fs::write(dir.join("out/in1.jpg"), "someone's").unwrap();
        // Smaller; larger; larger but not the same content (a cut, a resize); larger, beside the original.
        let jobs: Vec<Job> = (0..3).map(|n| job(n, dir.join(format!("out/in{n}.webp")))).chain([job(3, dir.join("in3.webp"))]).collect();
        let shared = Shared::new(jobs);
        let options = RunOptions { workers: 1, keep_dates: true, cpu_threads: 1, priority: win::Priority::Normal, only_smaller: true, existing: Existing::Rename };
        run(&shared, options, &|job, temp, ctx| {
            assert_eq!(ctx.give_up_above, Some(10));
            std::fs::write(temp, vec![0; if ctx.index == 0 { 4 } else { 30 }])?;
            let _ = job;
            Ok(Outcome { original_will_do: ctx.index != 2, ..Default::default() })
        });
        let size = |name: &str| std::fs::metadata(dir.join(name)).map(|m| m.len()).ok();
        assert_eq!((size("out/in0.webp"), size("out/in0.jpg")), (Some(4), None));
        // The file that was there already is not touched.
        assert_eq!((size("out/in1.webp"), std::fs::read(dir.join("out/in1 (2).jpg")).unwrap()), (None, b"1111111111".to_vec()));
        assert_eq!(std::fs::read(dir.join("out/in1.jpg")).unwrap(), b"someone's");
        assert_eq!(size("out/in2.webp"), Some(30));
        assert_eq!((size("in3.webp"), shared.status(3)), (None, Status::Skipped));
        assert_eq!((shared.done.load(Ordering::Relaxed), shared.output_size(1)), (3, 10));
        assert!(shared.message(1).unwrap().contains("in1 (2).jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_input_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("cf-batch-self-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("a.txt");
        std::fs::write(&input, "original").unwrap();
        // The output names the input through another path.
        let job = Job {
            input: InputFile { path: input.clone(), relative: "a.txt".into(), size: 8, kind: Kind::Image },
            output: dir.join(".").join("a.txt"),
            skip: false,
            renamed: false,
        };
        let shared = Shared::new(vec![job]);
        run(&shared, RunOptions { workers: 1, keep_dates: false, cpu_threads: 1, priority: win::Priority::Normal, only_smaller: false, existing: Existing::Rename }, &|_, temp, _| {
            std::fs::write(temp, "new")?;
            Ok(Outcome::default())
        });
        assert_eq!(shared.status(0), Status::Failed);
        assert_eq!(std::fs::read_to_string(&input).unwrap(), "original");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_thread_of_the_image_pool_has_the_batch_priority() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let dir = std::env::temp_dir().join(format!("cf-batch-priority-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Shared::new(jobs(&dir, 1));
        let seen = Mutex::new(Vec::new());
        let options = RunOptions { workers: 1, keep_dates: false, cpu_threads: 2, priority: win::Priority::BelowNormal, only_smaller: false, existing: Existing::Rename };
        run_in_pool(&shared, options, &|_, temp, _| {
            // One worker, two threads: the second only ever helps.
            *seen.lock().unwrap() = rayon::broadcast(|_| unsafe { GetThreadPriority(GetCurrentThread()) });
            std::fs::write(temp, "x")?;
            Ok(Outcome::default())
        });
        assert_eq!(*seen.lock().unwrap(), vec![THREAD_PRIORITY_BELOW_NORMAL; 2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_stops_new_work() {
        let dir = std::env::temp_dir().join(format!("cf-batch-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Shared::new(jobs(&dir, 6));
        let counter = AtomicUsize::new(0);
        run(&shared, RunOptions { workers: 1, keep_dates: false, cpu_threads: 1, priority: win::Priority::Normal, only_smaller: false, existing: Existing::Rename }, &|job, temp, ctx| {
            if counter.fetch_add(1, Ordering::SeqCst) == 1 {
                ctx.shared().request_cancel();
            }
            std::fs::write(temp, std::fs::read(&job.input.path)?)?;
            Ok(Outcome::default())
        });
        assert_eq!(shared.done.load(Ordering::Relaxed), 1);
        assert_eq!(shared.canceled_files.load(Ordering::Relaxed), 1);
        assert_eq!(shared.status(5), Status::Pending);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

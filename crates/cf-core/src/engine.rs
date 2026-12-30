//! A batch from start to end, the same for the window and the command line: plan every output, then run the
//! workers for the kind of file.

use std::path::Path;
use std::sync::Arc;

use crate::batch::{self, Ctx, Job, Outcome, RunOptions, Shared};
use crate::input::{InputFile, Kind};
use crate::plan::{self, Action, Existing, Layout, PlanOptions};
use crate::settings::Settings;
use crate::{Error, Result, audio, image, util, video, win};

/// The output extension a tab's settings give.
pub fn extension(kind: Kind, settings: &Settings) -> &'static str {
    match kind {
        Kind::Image => settings.images.options.format.extension(),
        Kind::Audio => settings.audio.options.extension(),
        Kind::Video => settings.video.options.extension(),
    }
}

/// Plans every file's output. Fails only when the output folder is not usable.
pub fn prepare(kind: Kind, files: &[InputFile], settings: &Settings) -> Result<Arc<Shared>> {
    let destination = settings.destination(kind);
    if destination.layout != Layout::BesideOriginal && !plan::is_full_folder_path(&destination.folder) {
        return Err(Error::msg("Choose an output folder: a full path such as C:\\Converted or \\\\server\\share\\Converted."));
    }
    if let Some(c) = plan::bad_name_char(&destination.name_suffix) {
        return Err(Error::msg(format!("\"Name ends\" has a character that a file name cannot contain: {c}")));
    }
    let options = PlanOptions {
        root: &destination.folder,
        layout: destination.layout,
        existing: destination.existing,
        extension: extension(kind, settings),
        name_suffix: destination.name_suffix.trim(),
    };
    // Replace never needs to know what exists (the converter checks inputs by identity before replacing).
    let check_disk = destination.existing != Existing::Replace;
    let mut planned = plan::plan(files, &options, &|p: &Path| check_disk && p.exists());
    // Skip resumes a batch: an original that was kept last time, because its result was larger, is done too.
    if destination.only_smaller && destination.existing == Existing::Skip {
        for p in planned.iter_mut().filter(|p| p.action == Action::Convert) {
            let input = &files[p.input].path;
            let kept = p.output.with_extension(input.extension().unwrap_or_default());
            if kept.exists() && !win::same_file(&kept, input) {
                p.action = Action::SkipExisting;
            }
        }
    }
    Ok(Shared::new(Job::from_plan(files, planned)))
}

fn image_file(job: &Job, temp: &Path, options: &image::ImageOptions, ctx: &Ctx) -> Result<Outcome> {
    let data = read_pooled(&job.input.path)?;
    let extension = util::extension_lower(&job.input.path);
    let converted = cf_native::stop::stoppable(&ctx.shared().cancel, || image::convert(&data, &extension, options, ctx.threads));
    cf_native::pool::give(data);
    let converted = converted?;
    if ctx.canceled() {
        cf_native::pool::give(converted.bytes);
        return Ok(Outcome::default());
    }
    let written = write_spliced(temp, &converted.bytes, converted.splice.as_ref());
    cf_native::pool::give(converted.bytes);
    written?;
    // Not when something was to be taken out of the picture.
    let original_will_do = converted.same_size && options.metadata == image::Metadata::KeepAll && !options.strip_gps;
    Ok(Outcome { note: converted.note, original_will_do, too_large: false })
}

/// Reads a whole file into a buffer from the worker's pool.
fn read_pooled(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let expected = file.metadata()?.len() as usize;
    let mut buffer = cf_native::pool::take(expected);
    let mut filled = 0;
    let result = loop {
        if filled == buffer.len() {
            // At the expected end: anything more (the file grew) is read the ordinary way.
            let mut rest = Vec::new();
            match file.read_to_end(&mut rest) {
                Ok(_) => {
                    buffer.extend_from_slice(&rest);
                    break Ok(());
                }
                Err(e) => break Err(e),
            }
        }
        match file.read(&mut buffer[filled..]) {
            Ok(0) => {
                buffer.truncate(filled);
                break Ok(());
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => break Err(e),
        }
    };
    match result {
        Ok(()) => Ok(buffer),
        Err(e) => {
            cf_native::pool::give(buffer);
            Err(e.into())
        }
    }
}

/// Writes `bytes` with `splice` put in at its offset (a JPEG's EXIF and XMP markers), without joining them in memory.
fn write_spliced(path: &Path, bytes: &[u8], splice: Option<&(usize, Vec<u8>)>) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    match splice {
        Some((at, extra)) if *at <= bytes.len() => {
            file.write_all(&bytes[..*at])?;
            file.write_all(extra)?;
            file.write_all(&bytes[*at..])?;
        }
        _ => file.write_all(bytes)?,
    }
    Ok(())
}

/// Runs the batch to the end (blocking). `settings` is a snapshot taken when it started.
pub fn run(kind: Kind, shared: &Arc<Shared>, settings: &Settings) {
    let _awake = settings.stay_awake.then(win::StayAwake::new);
    let cpus = crate::logical_cpus();
    let destination = settings.destination(kind);
    let run_options = |workers| RunOptions {
        workers,
        keep_dates: settings.keep_dates,
        cpu_threads: cpus,
        priority: settings.priority,
        only_smaller: destination.only_smaller,
        existing: destination.existing,
    };
    match kind {
        Kind::Image => {
            let options = settings.images.options.clone();
            // A decoded picture is up to about 8 times its file (JPEG), with the resize and output buffers beside it.
            let largest = shared.jobs.iter().map(|j| j.input.size).max().unwrap_or(0);
            let per_file = largest.saturating_mul(8).clamp(32 << 20, 1536 << 20);
            let sizes: Vec<u64> = shared.jobs.iter().map(|j| j.input.size).collect();
            let workers = if settings.threads == 0 { batch::auto_workers(&sizes, cpus, per_file) } else { settings.workers() };
            batch::run_in_pool(shared, run_options(workers), &|job, temp, ctx| image_file(job, temp, &options, ctx));
        }
        Kind::Audio => {
            let options = settings.audio.options.clone();
            let sizes: Vec<u64> = shared.jobs.iter().map(|j| j.input.size).collect();
            let workers = if settings.threads == 0 { batch::auto_workers(&sizes, cpus, 96 << 20) } else { settings.workers() };
            batch::run(shared, run_options(workers), &|job, temp, ctx| audio::convert_file(job, temp, &options, ctx));
        }
        Kind::Video => {
            let mut options = settings.video.options.clone();
            options.priority = settings.priority;
            let job_object = win::Job::new();
            let largest = largest_output_class(shared, &options);
            let parallel = options.parallel_jobs(largest, cpus, shared.jobs.len());
            // Each encode gets an equal share of the processor.
            batch::run(shared, run_options(parallel), &|job, temp, ctx| video::convert_file(job, temp, &options, ctx, job_object.as_ref()));
        }
    }
}

/// The largest output class a video batch will make, 1080 for 1080p (from the first files' headers: probing is fast).
fn largest_output_class(shared: &Shared, options: &video::VideoOptions) -> u32 {
    let mut largest = 0;
    for job in shared.jobs.iter().take(64) {
        if let Ok(info) = crate::media::probe(&job.input.path)
            && let Some(v) = info.video()
        {
            let (w, h) = v.display_size();
            largest = largest.max(options.output_class(w, h));
        }
    }
    if largest == 0 { 1080 } else { largest }
}


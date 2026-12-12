//! A batch from start to end, the same for the window and the command line: plan every output, then run the
//! workers for the kind of file.

use std::path::Path;
use std::sync::Arc;

use crate::batch::{self, Ctx, Job, Outcome, RunOptions, Shared};
use crate::input::{InputFile, Kind};
use crate::plan::{self, Existing, Layout, PlanOptions};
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
    let options = PlanOptions {
        root: &destination.folder,
        layout: destination.layout,
        existing: destination.existing,
        extension: extension(kind, settings),
        name_suffix: destination.name_suffix.trim(),
    };
    // Replace never needs to know what exists (the converter checks inputs by identity before replacing).
    let check_disk = destination.existing != Existing::Replace;
    let planned = plan::plan(files, &options, &|p: &Path| check_disk && p.exists());
    Ok(Shared::new(Job::from_plan(files, planned)))
}

fn image_file(job: &Job, temp: &Path, options: &image::ImageOptions, ctx: &Ctx) -> Result<Outcome> {
    let data = std::fs::read(&job.input.path)?;
    let extension = util::extension_lower(&job.input.path);
    let converted = image::convert(&data, &extension, options, ctx.threads)?;
    if ctx.canceled() {
        return Ok(Outcome::default());
    }
    std::fs::write(temp, &converted.bytes)?;
    Ok(Outcome { note: converted.note })
}

/// Runs the batch to the end (blocking). `settings` is a snapshot taken when it started.
pub fn run(kind: Kind, shared: &Arc<Shared>, settings: &Settings) {
    let _awake = settings.stay_awake.then(win::StayAwake::new);
    let cpus = crate::logical_cpus();
    match kind {
        Kind::Image => {
            let options = settings.images.options.clone();
            let run = RunOptions { workers: settings.workers(), keep_dates: settings.keep_dates, cpu_threads: cpus, priority: settings.priority };
            batch::run_in_pool(shared, run, &|job, temp, ctx| image_file(job, temp, &options, ctx));
        }
        Kind::Audio => {
            let options = settings.audio.options.clone();
            let run = RunOptions { workers: settings.workers(), keep_dates: settings.keep_dates, cpu_threads: cpus, priority: settings.priority };
            batch::run(shared, run, &|job, temp, ctx| audio::convert_file(job, temp, &options, ctx));
        }
        Kind::Video => {
            let mut options = settings.video.options.clone();
            options.priority = settings.priority;
            let job_object = win::Job::new();
            let largest = largest_output_height(shared, &options);
            let parallel = options.parallel_jobs(largest, cpus);
            // Each encode gets an equal share of the processor.
            let run = RunOptions { workers: parallel, keep_dates: settings.keep_dates, cpu_threads: cpus, priority: settings.priority };
            batch::run(shared, run, &|job, temp, ctx| video::convert_file(job, temp, &options, ctx, job_object.as_ref()));
        }
    }
}

/// The tallest output a video batch will make (from the first files' headers: probing is fast).
fn largest_output_height(shared: &Shared, options: &video::VideoOptions) -> u32 {
    let mut tallest = 0;
    for job in shared.jobs.iter().take(64) {
        if let Ok(info) = crate::media::probe(&job.input.path)
            && let Some(v) = info.video()
        {
            let (_, h) = v.display_size();
            let h = if options.max_height > 0 { h.min(options.max_height) } else { h };
            tallest = tallest.max(h);
        }
    }
    if tallest == 0 { 1080 } else { tallest }
}


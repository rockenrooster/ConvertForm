//! One tab's state: its files (added in the background, so a folder of 40,000 photos never stalls the window), its
//! running or last batch, and for video the facts about each file (probed in the background).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use cf_core::batch::{Shared, Status};
use cf_core::input::{self, InputFile, Kind};
use cf_core::settings::Settings;
use cf_core::{Result, engine};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Filter {
    #[default]
    All,
    Failed,
    Notes,
}

pub struct Tab {
    pub kind: Kind,
    pub files: Vec<InputFile>,
    seen: HashSet<String>,
    pub batch: Option<Arc<Shared>>,
    runner: Option<JoinHandle<()>>,
    adding: Vec<(Arc<AtomicBool>, JoinHandle<Vec<InputFile>>)>,
    pub selected: BTreeSet<usize>,
    pub anchor: Option<usize>,
    pub filter: Filter,
    /// Video: a one-line summary per file (None while being probed or when it failed).
    pub facts: HashMap<PathBuf, String>,
    probe_tx: Option<Sender<PathBuf>>,
    probe_rx: Option<Receiver<(PathBuf, String)>>,
    probing: Arc<Mutex<HashSet<PathBuf>>>,
    /// The order the list shows (sorted by a column); indices into `files`.
    pub order: Vec<usize>,
    pub sort: Option<(Column, bool)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Name,
    Folder,
    Size,
    Status,
}

impl Tab {
    pub fn new(kind: Kind) -> Tab {
        Tab {
            kind,
            files: Vec::new(),
            seen: HashSet::new(),
            batch: None,
            runner: None,
            adding: Vec::new(),
            selected: BTreeSet::new(),
            anchor: None,
            filter: Filter::All,
            facts: HashMap::new(),
            probe_tx: None,
            probe_rx: None,
            probing: Arc::new(Mutex::new(HashSet::new())),
            order: Vec::new(),
            sort: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.runner.as_ref().is_some_and(|r| !r.is_finished())
    }

    pub fn is_adding(&self) -> bool {
        !self.adding.is_empty()
    }

    /// Adds already-collected files (duplicates are skipped).
    pub fn add_files(&mut self, files: impl IntoIterator<Item = InputFile>) -> usize {
        let before = self.files.len();
        for file in files {
            if self.seen.insert(file.path.to_string_lossy().to_lowercase()) {
                self.files.push(file);
            }
        }
        let added = self.files.len() - before;
        if added > 0 {
            self.resort();
        }
        added
    }

    /// Collects dropped or picked files and folders in the background.
    pub fn add_paths(&mut self, paths: Vec<PathBuf>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let kind = self.kind;
        let handle = std::thread::spawn(move || {
            let accept = move |k: Kind| k == kind || (kind == Kind::Audio && k == Kind::Video);
            input::collect(&paths, &accept, &flag)
        });
        self.adding.push((cancel, handle));
    }

    /// Takes in finished background scans; returns how many files were added.
    pub fn poll(&mut self) -> usize {
        let mut finished = Vec::new();
        let mut i = 0;
        while i < self.adding.len() {
            if self.adding[i].1.is_finished() {
                let (_, handle) = self.adding.remove(i);
                if let Ok(files) = handle.join() {
                    finished.push(files);
                }
            } else {
                i += 1;
            }
        }
        let mut added = 0;
        for files in finished {
            added += self.add_files(files);
        }
        self.poll_probes();
        added
    }

    pub fn clear(&mut self) {
        if self.is_running() {
            return;
        }
        // Folders still being read stop, and what they found is not taken in.
        for (cancel, _) in self.adding.drain(..) {
            cancel.store(true, Ordering::Relaxed);
        }
        self.files.clear();
        self.seen.clear();
        self.selected.clear();
        self.anchor = None;
        self.batch = None;
        self.order.clear();
        self.filter = Filter::All;
    }

    pub fn remove_selected(&mut self) {
        if self.is_running() || self.selected.is_empty() {
            return;
        }
        let selected = std::mem::take(&mut self.selected);
        let mut index = 0;
        self.files.retain(|file| {
            let keep = !selected.contains(&index);
            if !keep {
                self.seen.remove(&file.path.to_string_lossy().to_lowercase());
            }
            index += 1;
            keep
        });
        // Statuses belong to the old list.
        self.batch = None;
        self.anchor = None;
        self.resort();
    }

    /// The status of a file in the current or last batch (None before any batch, or for files added after it).
    pub fn status(&self, index: usize) -> Option<Status> {
        self.batch.as_ref().filter(|b| index < b.total()).map(|b| b.status(index))
    }

    pub fn start(&mut self, settings: &Settings, only: Option<&[usize]>) -> Result<()> {
        if self.is_running() || self.files.is_empty() {
            return Ok(());
        }
        let files: Vec<InputFile> = match only {
            Some(indices) => indices.iter().filter_map(|&i| self.files.get(i).cloned()).collect(),
            None => self.files.clone(),
        };
        // Planned first: when the output folder is not usable, the list stays as it is.
        let shared = engine::prepare(self.kind, &files, settings)?;
        self.batch = Some(Arc::clone(&shared));
        if only.is_some() {
            // A retry: the retried files become the list's first rows so statuses line up.
            let retried: HashSet<String> = files.iter().map(|f| f.path.to_string_lossy().to_lowercase()).collect();
            let rest: Vec<InputFile> = self.files.drain(..).filter(|f| !retried.contains(&f.path.to_string_lossy().to_lowercase())).collect();
            self.files = files.clone();
            self.files.extend(rest);
            self.selected.clear();
            self.resort();
        }
        let kind = self.kind;
        let snapshot = settings.clone();
        self.runner = Some(std::thread::spawn(move || engine::run(kind, &shared, &snapshot)));
        Ok(())
    }

    pub fn cancel(&self) {
        if let Some(batch) = &self.batch {
            batch.request_cancel();
        }
    }

    pub fn failed_indices(&self) -> Vec<usize> {
        (0..self.files.len()).filter(|&i| matches!(self.status(i), Some(Status::Failed | Status::Canceled))).collect()
    }

    /// Asks for video facts for these files (once each).
    pub fn want_facts(&mut self, indices: impl Iterator<Item = usize>) {
        if self.kind != Kind::Video {
            return;
        }
        if self.probe_tx.is_none() {
            let (tx, rx) = channel::<PathBuf>();
            let (done_tx, done_rx) = channel::<(PathBuf, String)>();
            // A few probing threads: headers only, so this is quick and light.
            let rx = Arc::new(Mutex::new(rx));
            for _ in 0..3 {
                let rx = Arc::clone(&rx);
                let done_tx = done_tx.clone();
                std::thread::spawn(move || {
                    loop {
                        let next = rx.lock().ok().and_then(|r| r.recv().ok());
                        let Some(path) = next else { break };
                        let summary = match cf_core::media::probe(&path) {
                            Ok(info) => {
                                let mut s = info.summary();
                                if info.duration > 0.0 {
                                    s = format!("{} · {}", cf_core::util::human_duration(std::time::Duration::from_secs_f64(info.duration)), s);
                                }
                                s
                            }
                            Err(e) => format!("⚠ {}", e.message),
                        };
                        if done_tx.send((path, summary)).is_err() {
                            break;
                        }
                    }
                });
            }
            self.probe_tx = Some(tx);
            self.probe_rx = Some(done_rx);
        }
        let Some(tx) = &self.probe_tx else { return };
        let mut probing = self.probing.lock().unwrap_or_else(|e| e.into_inner());
        for index in indices {
            let Some(file) = self.files.get(index) else { continue };
            if self.facts.contains_key(&file.path) || probing.contains(&file.path) {
                continue;
            }
            probing.insert(file.path.clone());
            let _ = tx.send(file.path.clone());
        }
    }

    fn poll_probes(&mut self) {
        let Some(rx) = &self.probe_rx else { return };
        while let Ok((path, summary)) = rx.try_recv() {
            if let Ok(mut probing) = self.probing.lock() {
                probing.remove(&path);
            }
            self.facts.insert(path, summary);
        }
    }

    /// Re-applies the sort to the display order.
    pub fn resort(&mut self) {
        let mut order: Vec<usize> = (0..self.files.len()).collect();
        if let Some((column, ascending)) = self.sort {
            let files = &self.files;
            let key_status = |i: usize| self.status(i).map_or(0, |s| s as u8 as usize + 1);
            match column {
                Column::Name => order.sort_by_cached_key(|&i| files[i].path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()),
                Column::Folder => order.sort_by_cached_key(|&i| files[i].relative.parent().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default()),
                Column::Size => order.sort_by_key(|&i| files[i].size),
                Column::Status => order.sort_by_key(|&i| key_status(i)),
            }
            if !ascending {
                order.reverse();
            }
        }
        self.order = order;
    }

    /// The rows to show, after the filter.
    pub fn visible(&self) -> Vec<usize> {
        match self.filter {
            Filter::All => self.order.clone(),
            Filter::Failed => self.order.iter().copied().filter(|&i| matches!(self.status(i), Some(Status::Failed))).collect(),
            Filter::Notes => self.order.iter().copied().filter(|&i| self.batch.as_ref().is_some_and(|b| i < b.total() && b.message(i).is_some())).collect(),
        }
    }

    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_drops_files_still_being_added() {
        let dir = std::env::temp_dir().join(format!("cf-clear-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"not really").unwrap();
        let mut tab = Tab::new(Kind::Image);
        tab.add_paths(vec![dir.clone()]);
        // The folder is read before Clear, and taken in after it.
        while tab.adding.iter().any(|(_, handle)| !handle.is_finished()) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        tab.clear();
        tab.poll();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(tab.files.is_empty() && !tab.is_adding());
    }
}

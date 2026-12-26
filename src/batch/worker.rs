use super::{Options, clean::clean};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
};
use walkdir::WalkDir;
pub struct Batch {
    pub inputs: Vec<PathBuf>,
    pub output: Option<PathBuf>,
    pub jobs: usize,
    pub opt: Options,
}
pub enum Event {
    Start(usize),
    Progress(usize, String, i32, i32),
    Done(usize, Result<(PathBuf, i32), String>),
    End,
}
pub fn jobs() -> usize {
    thread::available_parallelism()
        .map_or(2, usize::from)
        .min(4)
}
/// True for files named by an earlier export, which folder scans skip.
pub fn generated(p: &Path) -> bool {
    let name = p
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    name.ends_with("_clean")
        || name.rsplit_once("_clean (").is_some_and(|(_, s)| {
            s.strip_suffix(')')
                .is_some_and(|s| s.parse::<usize>().is_ok())
        })
}
fn process(
    src: &Path,
    batch: &Batch,
    cancel: &AtomicBool,
    progress: impl FnMut(i32, i32),
) -> Result<(PathBuf, i32)> {
    let dest = batch
        .output
        .as_deref()
        .or_else(|| src.parent())
        .context("Thiếu thư mục xuất")?;
    std::fs::create_dir_all(dest)?;
    let tmp = tempfile::Builder::new()
        .suffix(".partial")
        .tempfile_in(dest)?
        .into_temp_path();
    let pages = clean(src, &tmp, &batch.opt, cancel, progress)?;
    ensure!(!cancel.load(Ordering::Relaxed), "Đã dừng");
    let stem = src
        .file_stem()
        .context("Tên PDF không hợp lệ")?
        .to_string_lossy();
    let mut tmp = tmp;
    for k in 1.. {
        let suffix = if k == 1 {
            String::new()
        } else {
            format!(" ({k})")
        };
        let path = dest.join(format!("{stem}_clean{suffix}.pdf"));
        match tmp.persist_noclobber(&path) {
            Ok(()) => return Ok((path, pages)),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => tmp = e.path,
            Err(e) => return Err(e.error.into()),
        }
    }
    unreachable!()
}
impl Batch {
    pub fn start(self, cancel: Arc<AtomicBool>) -> (mpsc::Receiver<Event>, thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || run(self, cancel, tx));
        (rx, worker)
    }
}

fn run(batch: Batch, cancel: Arc<AtomicBool>, tx: Sender<Event>) {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let mut errors = Vec::new();
    for input in &batch.inputs {
        for item in WalkDir::new(input) {
            if cancel.load(Ordering::Relaxed) {
                let _ = tx.send(Event::End);
                return;
            }
            let entry = match item {
                Ok(e) => e,
                Err(e) => {
                    errors.push(e.to_string());
                    continue;
                }
            };
            let p = entry.path();
            if !entry.file_type().is_file()
                || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                || entry.depth() > 0 && generated(p)
            {
                continue;
            }
            match p.canonicalize() {
                Ok(id) => {
                    if seen.insert(id) {
                        paths.push(p.to_owned())
                    }
                }
                Err(e) => errors.push(format!("{} · {e}", p.display())),
            }
        }
    }
    paths.sort();
    if paths.is_empty() && errors.is_empty() {
        errors.push("Không tìm thấy PDF".into())
    }
    let _ = tx.send(Event::Start(paths.len() + errors.len()));
    for err in errors {
        let _ = tx.send(Event::Done(0, Err(err)));
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    thread::scope(|scope| {
        for worker in 0..batch.jobs.min(paths.len()) {
            let (paths, tx, cancel, batch, next) = (&paths, &tx, &cancel, &batch, &next);
            scope.spawn(move || {
                while !cancel.load(Ordering::Relaxed) {
                    let Some(src) = paths.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    let name = src.file_name().unwrap_or_default().to_string_lossy();
                    let mut last = std::time::Instant::now();
                    let progress = |i, n| {
                        if i == 1 || i == n || last.elapsed().as_millis() > 150 {
                            let _ = tx.send(Event::Progress(worker, name.to_string(), i, n));
                            last = std::time::Instant::now();
                        }
                    };
                    let result = process(src, batch, cancel, progress)
                        .map_err(|e| format!("{} · {e:#}", src.display()));
                    if result.is_err() && cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if tx.send(Event::Done(worker, result)).is_err() {
                        break;
                    }
                }
            });
        }
    });
    let _ = tx.send(Event::End);
}
#[cfg(test)]
#[test]
fn output_names() {
    assert!(generated(Path::new("A_clean (12).PDF")));
    assert!(!generated(Path::new("A_cleaning.pdf")));
}

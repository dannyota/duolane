use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn collect(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(&entry.path(), found);
        } else if kind.is_fifo() {
            found.push(entry.path());
        }
    }
}

pub fn release(root: &Path) {
    let mut found = Vec::new();
    collect(root, &mut found);
    let mut held: Vec<_> = found
        .iter()
        .filter_map(|path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .ok()
        })
        .collect();
    for path in &found {
        let _ = std::fs::remove_file(path);
    }
    for fifo in &mut held {
        let _ = fifo.write_all(&b"go\n".repeat(16));
    }
    if !held.is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

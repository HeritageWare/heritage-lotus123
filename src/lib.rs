//! Interactive Lotus 1-2-3 worksheets and WK1 inspection, import, and writing.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub mod formula;
mod print;
mod query;
pub mod sheet;
pub mod tui;
pub mod wk1;

fn write_atomic(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (mut file, temporary) = loop {
        let path = directory.join(format!(
            ".lotus-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (file, path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        if replace {
            fs::rename(&temporary, path)
        } else {
            // Publish only if the name is still free after the confirmation check.
            fs::hard_link(&temporary, path)
        }
    })();
    let _ = fs::remove_file(temporary);
    result
}

use std::io;
use std::path::{Path, PathBuf};

use crate::clock::Day;

const EXTENSION: &str = ".log";

pub(crate) fn path(folder: &Path, day: Day) -> PathBuf {
    folder.join(format!("{day}{EXTENSION}"))
}

pub(crate) fn newest(folder: &Path) -> io::Result<Option<Day>> {
    Ok(days(folder)?.pop())
}

pub(crate) fn days(folder: &Path) -> io::Result<Vec<Day>> {
    let mut days = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name();
        let day = name
            .to_str()
            .and_then(|name| name.strip_suffix(EXTENSION))
            .and_then(Day::parse);
        days.extend(day);
    }
    days.sort_unstable();
    Ok(days)
}

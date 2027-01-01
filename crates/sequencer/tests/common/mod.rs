use openbell_sequencer::{DiskFile, Entry, Error, Header, Log};

pub(crate) const HEADER: Header = Header {
    trading_day: 20_270_101,
    rules_version: 3,
};

pub(crate) type Written = (u64, u64, Vec<u8>);

pub(crate) fn entries_of(batch: &[(u64, Vec<u8>)]) -> Vec<Entry<'_>> {
    batch
        .iter()
        .map(|(time, bytes)| Entry { time: *time, bytes })
        .collect()
}

pub(crate) fn append<F: DiskFile>(
    log: &mut Log<F>,
    batch: &[(u64, Vec<u8>)],
) -> Result<Vec<Written>, Error> {
    let stamps = log.append(1, &entries_of(batch))?;
    Ok(stamps
        .iter()
        .zip(batch)
        .map(|(stamp, (_, bytes))| (stamp.number, stamp.time, bytes.clone()))
        .collect())
}

pub(crate) fn read<F: DiskFile>(log: &Log<F>) -> Vec<Written> {
    let mut entries = log.entries();
    let mut all = Vec::new();
    while let Some(entry) = entries.next_entry().expect("a readable log") {
        all.push((entry.number, entry.time, entry.bytes.to_vec()));
    }
    all
}

pub(crate) fn read_opening<F: DiskFile>(log: &Log<F>) -> Vec<(u64, Vec<u8>)> {
    let mut opening = log.opening();
    let mut all = Vec::new();
    while let Some(entry) = opening.next_entry().expect("a readable opening") {
        all.push((entry.time, entry.bytes.to_vec()));
    }
    all
}

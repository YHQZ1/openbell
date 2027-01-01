use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use openbell_sequencer::{Disk, DiskFile};

use crate::random::Random;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Error,
    ProcessDies,
    PowerFails,
}

enum Change {
    Write { offset: usize, bytes: Vec<u8> },
    Truncate(usize),
}

enum NameChange {
    Create(PathBuf, usize),
    Rename(PathBuf, PathBuf),
}

#[derive(Default)]
struct Inode {
    cache: Vec<u8>,
    durable: Vec<u8>,
    unsynced: Vec<Change>,
    locked: bool,
}

#[derive(Default)]
struct State {
    inodes: Vec<Inode>,
    names: BTreeMap<PathBuf, usize>,
    durable_names: BTreeMap<PathBuf, usize>,
    unsynced_names: Vec<NameChange>,
    operations: u64,
    fault: Option<(u64, Fault)>,
    dead: Option<Fault>,
}

enum Outcome {
    Succeed,
    Fail,
}

impl State {
    fn step(&mut self) -> io::Result<Outcome> {
        if self.dead.is_some() {
            return Err(failure());
        }
        self.operations += 1;
        match self.fault {
            Some((at, fault)) if at == self.operations => {
                if fault != Fault::Error {
                    self.dead = Some(fault);
                }
                Ok(Outcome::Fail)
            }
            _ => Ok(Outcome::Succeed),
        }
    }
}

fn failure() -> io::Error {
    io::Error::other("pretend failure")
}

fn apply(bytes: &mut Vec<u8>, offset: usize, new: &[u8]) {
    if bytes.len() < offset + new.len() {
        bytes.resize(offset + new.len(), 0);
    }
    bytes[offset..][..new.len()].copy_from_slice(new);
}

#[derive(Clone, Default)]
pub(crate) struct PretendDisk(Rc<RefCell<State>>);

impl PretendDisk {
    pub(crate) fn operations(&self) -> u64 {
        self.0.borrow().operations
    }

    pub(crate) fn fail_after(&self, operations: u64, fault: Fault) {
        let mut state = self.0.borrow_mut();
        state.fault = Some((state.operations + operations, fault));
    }

    pub(crate) fn restart(&self, random: &mut Random) {
        let mut state = self.0.borrow_mut();
        if state.dead == Some(Fault::PowerFails) {
            drop(state);
            self.power_failure(random);
            state = self.0.borrow_mut();
        }
        state.dead = None;
        state.fault = None;
        assert!(state.inodes.iter().all(|inode| !inode.locked));
    }

    pub(crate) fn power_failure(&self, random: &mut Random) {
        let mut state = self.0.borrow_mut();
        let state = &mut *state;
        for inode in &mut state.inodes {
            let mut changes = std::mem::take(&mut inode.unsynced);
            for at in (1..changes.len()).rev() {
                changes.swap(at, random.below(at + 1));
            }
            for change in changes {
                survive(&mut inode.durable, change, random);
            }
            inode.cache.clone_from(&inode.durable);
        }
        for change in std::mem::take(&mut state.unsynced_names) {
            if random.below(2) == 0 {
                rename_in(&mut state.durable_names, &change);
            }
        }
        state.names.clone_from(&state.durable_names);
        state.dead = None;
        state.fault = None;
    }

    pub(crate) fn install(&self, path: &Path, bytes: &[u8]) {
        let mut file = self.open_or_create(path).unwrap();
        file.write_at(bytes, 0).unwrap();
        file.sync().unwrap();
        self.sync_directory(path).unwrap();
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.0.borrow().names.contains_key(path)
    }

    pub(crate) fn cached(&self, path: &Path) -> Vec<u8> {
        let state = self.0.borrow();
        state.inodes[state.names[path]].cache.clone()
    }
}

fn survive(durable: &mut Vec<u8>, change: Change, random: &mut Random) {
    match (change, random.below(4)) {
        (_, 0) => {}
        (Change::Truncate(length), _) => durable.resize(length, 0),
        (Change::Write { offset, bytes }, 1) => apply(durable, offset, &bytes),
        (Change::Write { offset, bytes }, _) => {
            let piece = 1 + random.below(bytes.len().max(1));
            for (number, part) in bytes.chunks(piece).enumerate() {
                let at = offset + number * piece;
                match random.below(3) {
                    0 => apply(durable, at, part),
                    1 if durable.len() < at + part.len() => durable.resize(at + part.len(), 0),
                    _ => {}
                }
            }
        }
    }
}

fn rename_in(names: &mut BTreeMap<PathBuf, usize>, change: &NameChange) {
    match change {
        NameChange::Create(path, inode) => {
            names.insert(path.clone(), *inode);
        }
        NameChange::Rename(from, to) => {
            if let Some(inode) = names.remove(from) {
                names.insert(to.clone(), inode);
            }
        }
    }
}

pub(crate) struct PretendFile {
    disk: PretendDisk,
    inode: usize,
    holds_lock: std::cell::Cell<bool>,
}

impl Drop for PretendFile {
    fn drop(&mut self) {
        if self.holds_lock.get() {
            self.disk.0.borrow_mut().inodes[self.inode].locked = false;
        }
    }
}

impl PretendDisk {
    fn handle(&self, inode: usize) -> PretendFile {
        PretendFile {
            disk: self.clone(),
            inode,
            holds_lock: false.into(),
        }
    }
}

impl Disk for PretendDisk {
    type File = PretendFile;

    fn open(&self, path: &Path) -> io::Result<PretendFile> {
        let found = self.0.borrow().names.get(path).copied();
        found
            .map(|inode| self.handle(inode))
            .ok_or_else(|| ErrorKind::NotFound.into())
    }

    fn open_or_create(&self, path: &Path) -> io::Result<PretendFile> {
        if let Ok(file) = self.open(path) {
            return Ok(file);
        }
        let mut state = self.0.borrow_mut();
        if let Outcome::Fail = state.step()? {
            return Err(failure());
        }
        let inode = state.inodes.len();
        state.inodes.push(Inode::default());
        state.names.insert(path.into(), inode);
        state
            .unsynced_names
            .push(NameChange::Create(path.into(), inode));
        drop(state);
        Ok(self.handle(inode))
    }

    fn exists(&self, path: &Path) -> io::Result<bool> {
        Ok(self.0.borrow().names.contains_key(path))
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let mut state = self.0.borrow_mut();
        if let Outcome::Fail = state.step()? {
            return Err(failure());
        }
        let change = NameChange::Rename(from.into(), to.into());
        rename_in(&mut state.names, &change);
        state.unsynced_names.push(change);
        Ok(())
    }

    fn sync_directory(&self, _path: &Path) -> io::Result<()> {
        let mut state = self.0.borrow_mut();
        if let Outcome::Fail = state.step()? {
            return Err(failure());
        }
        let state = &mut *state;
        for change in std::mem::take(&mut state.unsynced_names) {
            rename_in(&mut state.durable_names, &change);
        }
        Ok(())
    }
}

impl DiskFile for PretendFile {
    fn try_lock(&self) -> io::Result<bool> {
        let mut state = self.disk.0.borrow_mut();
        let inode = &mut state.inodes[self.inode];
        if inode.locked {
            return Ok(false);
        }
        inode.locked = true;
        self.holds_lock.set(true);
        Ok(true)
    }

    fn length(&self) -> io::Result<u64> {
        Ok(self.disk.0.borrow().inodes[self.inode].cache.len() as u64)
    }

    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        let state = self.disk.0.borrow();
        let bytes = state.inodes[self.inode]
            .cache
            .get(offset as usize..)
            .and_then(|rest| rest.get(..buffer.len()))
            .ok_or(ErrorKind::UnexpectedEof)?;
        buffer.copy_from_slice(bytes);
        Ok(())
    }

    fn write_at(&mut self, bytes: &[u8], offset: u64) -> io::Result<()> {
        let mut state = self.disk.0.borrow_mut();
        let outcome = state.step()?;
        let written = match outcome {
            Outcome::Succeed => bytes,
            Outcome::Fail => &bytes[..bytes.len() / 2],
        };
        let inode = &mut state.inodes[self.inode];
        apply(&mut inode.cache, offset as usize, written);
        inode.unsynced.push(Change::Write {
            offset: offset as usize,
            bytes: written.to_vec(),
        });
        match outcome {
            Outcome::Succeed => Ok(()),
            Outcome::Fail => Err(failure()),
        }
    }

    fn truncate(&mut self, length: u64) -> io::Result<()> {
        let mut state = self.disk.0.borrow_mut();
        if let Outcome::Fail = state.step()? {
            return Err(failure());
        }
        let inode = &mut state.inodes[self.inode];
        inode.cache.resize(length as usize, 0);
        inode.unsynced.push(Change::Truncate(length as usize));
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        let mut state = self.disk.0.borrow_mut();
        let outcome = state.step()?;
        let dead = state.dead.is_some();
        let inode = &mut state.inodes[self.inode];
        match outcome {
            Outcome::Succeed => {
                for change in std::mem::take(&mut inode.unsynced) {
                    match change {
                        Change::Write { offset, bytes } => {
                            apply(&mut inode.durable, offset, &bytes);
                        }
                        Change::Truncate(length) => inode.durable.resize(length, 0),
                    }
                }
                Ok(())
            }
            Outcome::Fail => {
                if !dead {
                    inode.unsynced.clear();
                }
                Err(failure())
            }
        }
    }
}

use std::io;
use std::path::Path;

use crate::disk::{Disk, DiskFile, beside};
use crate::error::Error;
use crate::format::{field, seal, sealed};

const MAGIC: [u8; 8] = *b"OBELVOTE";
const VERSION: u16 = 1;
const LENGTH: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Machine {
    A,
    B,
    C,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ballot {
    pub term: u64,
    pub vote: Option<Machine>,
    pub unsure: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loaded {
    Missing,
    Damaged,
    Good(Ballot),
}

impl Ballot {
    pub fn load_on<D: Disk>(disk: &D, path: &Path) -> Result<Loaded, Error> {
        let loaded = read(disk, path)?;
        if let Loaded::Good(ballot) = loaded {
            replace(disk, path, ballot)?;
        }
        Ok(loaded)
    }

    pub fn save_on<D: Disk>(self, disk: &D, path: &Path) -> Result<(), Error> {
        if let Loaded::Good(saved) = read(disk, path)? {
            let lower = self.term < saved.term;
            let changed =
                self.term == saved.term && saved.vote.is_some() && self.vote != saved.vote;
            if lower || changed {
                return Err(Error::BallotRefused { saved });
            }
        }
        replace(disk, path, self)
    }

    fn encode(self) -> [u8; LENGTH] {
        let mut bytes = [0; LENGTH];
        bytes[..8].copy_from_slice(&MAGIC);
        bytes[8..10].copy_from_slice(&VERSION.to_be_bytes());
        bytes[10..18].copy_from_slice(&self.term.to_be_bytes());
        bytes[18] = match self.vote {
            None => 0,
            Some(Machine::A) => 1,
            Some(Machine::B) => 2,
            Some(Machine::C) => 3,
        };
        bytes[19] = u8::from(self.unsure);
        seal(&mut bytes);
        bytes
    }
}

fn read<D: Disk>(disk: &D, path: &Path) -> Result<Loaded, Error> {
    let file = match disk.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Loaded::Missing),
        Err(error) => return Err(error.into()),
    };
    if file.length()? != LENGTH as u64 {
        return Ok(Loaded::Damaged);
    }
    let mut bytes = [0; LENGTH];
    file.read_at(&mut bytes, 0)?;
    if !sealed(&bytes) || field(&bytes, 0) != MAGIC {
        return Ok(Loaded::Damaged);
    }
    let version = u16::from_be_bytes(field(&bytes, 8));
    if version != VERSION {
        return Err(Error::UnknownFormat(version));
    }
    let vote = match bytes[18] {
        0 => None,
        1 => Some(Machine::A),
        2 => Some(Machine::B),
        3 => Some(Machine::C),
        _ => return Ok(Loaded::Damaged),
    };
    let unsure = match bytes[19] {
        0 => false,
        1 => true,
        _ => return Ok(Loaded::Damaged),
    };
    Ok(Loaded::Good(Ballot {
        term: u64::from_be_bytes(field(&bytes, 10)),
        vote,
        unsure,
    }))
}

fn replace<D: Disk>(disk: &D, path: &Path, ballot: Ballot) -> Result<(), Error> {
    let temporary = beside(path, ".new");
    let mut file = disk.open_or_create(&temporary)?;
    if !file.try_lock()? {
        return Err(Error::Locked);
    }
    file.truncate(0)?;
    file.write_at(&ballot.encode(), 0)?;
    file.sync()?;
    disk.rename(&temporary, path)?;
    disk.sync_directory(path)?;
    Ok(())
}

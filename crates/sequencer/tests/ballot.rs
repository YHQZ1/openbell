use std::fs;
use std::path::PathBuf;

use openbell_sequencer::{Ballot, Error, Loaded, Machine, OsDisk};
use tempfile::TempDir;

fn checksum(parts: &[&[u8]]) -> [u8; 4] {
    crc32fast::hash(&parts.concat()).to_be_bytes()
}

fn sealed(checked: Vec<u8>) -> Vec<u8> {
    let trailer = checksum(&[&checked]);
    [&checked[..], &trailer].concat()
}

struct Home {
    folder: TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().expect("a temporary folder"),
        }
    }

    fn path(&self) -> PathBuf {
        self.folder.path().join("ballot")
    }

    fn save(&self, ballot: Ballot) -> Result<(), Error> {
        ballot.save_on(&OsDisk, &self.path())
    }

    fn load(&self) -> Loaded {
        Ballot::load_on(&OsDisk, &self.path()).unwrap()
    }
}

fn ballot(term: u64, vote: Option<Machine>, unsure: bool) -> Ballot {
    Ballot { term, vote, unsure }
}

fn laid_out(version: u16, term: u64, vote: u8, unsure: u8) -> Vec<u8> {
    sealed(
        [
            &b"OBELVOTE"[..],
            &version.to_be_bytes(),
            &term.to_be_bytes(),
            &[vote, unsure],
        ]
        .concat(),
    )
}

#[test]
fn the_ballot_is_laid_out_as_documented_and_comes_back() {
    let home = Home::new();
    for (term, vote, byte) in [
        (1, None, 0),
        (2, Some(Machine::A), 1),
        (3, Some(Machine::B), 2),
        (u64::MAX, Some(Machine::C), 3),
    ] {
        for unsure in [false, true] {
            let saved = ballot(term, vote, unsure);
            home.save(saved).unwrap();
            let expected = laid_out(1, term, byte, u8::from(unsure));
            assert_eq!(fs::read(home.path()).unwrap(), expected);
            assert_eq!(home.load(), Loaded::Good(saved));
        }
    }
}

#[test]
fn a_missing_ballot_is_told_apart_from_a_damaged_one() {
    let home = Home::new();
    assert_eq!(home.load(), Loaded::Missing);
    assert!(!home.path().exists());
    for bytes in [
        Vec::new(),
        vec![0; 24],
        laid_out(1, 5, 4, 0),
        laid_out(1, 5, 0, 2),
    ] {
        fs::write(home.path(), &bytes).unwrap();
        assert_eq!(home.load(), Loaded::Damaged, "{bytes:?}");
        assert_eq!(fs::read(home.path()).unwrap(), bytes);
    }
}

#[test]
fn a_ballot_cut_at_any_byte_or_with_any_bit_flipped_is_damaged() {
    let home = Home::new();
    home.save(ballot(9, Some(Machine::B), false)).unwrap();
    let whole = fs::read(home.path()).unwrap();
    for length in 0..whole.len() {
        fs::write(home.path(), &whole[..length]).unwrap();
        assert_eq!(home.load(), Loaded::Damaged, "cut to {length}");
    }
    for bit in 0..whole.len() * 8 {
        let mut bytes = whole.clone();
        bytes[bit / 8] ^= 1 << (bit % 8);
        fs::write(home.path(), &bytes).unwrap();
        assert_eq!(home.load(), Loaded::Damaged, "bit {bit}");
    }
    let longer = [&whole[..], &[0]].concat();
    fs::write(home.path(), longer).unwrap();
    assert_eq!(home.load(), Loaded::Damaged);
}

#[test]
fn a_ballot_of_another_format_is_refused_and_left_alone() {
    let home = Home::new();
    let newer = laid_out(2, 5, 0, 0);
    fs::write(home.path(), &newer).unwrap();
    assert!(matches!(
        Ballot::load_on(&OsDisk, &home.path()),
        Err(Error::UnknownFormat(2))
    ));
    assert!(matches!(
        home.save(ballot(9, None, false)),
        Err(Error::UnknownFormat(2))
    ));
    assert_eq!(fs::read(home.path()).unwrap(), newer);
}

#[test]
fn a_term_is_never_lowered_and_a_vote_never_changed_within_it() {
    let home = Home::new();
    let saved = ballot(5, Some(Machine::A), true);
    home.save(saved).unwrap();
    let bytes = fs::read(home.path()).unwrap();
    for refused in [
        ballot(4, Some(Machine::A), true),
        ballot(4, None, false),
        ballot(5, Some(Machine::B), true),
        ballot(5, None, true),
    ] {
        assert!(
            matches!(home.save(refused), Err(Error::BallotRefused { saved: kept }) if kept == saved),
            "{refused:?}"
        );
        assert_eq!(fs::read(home.path()).unwrap(), bytes);
    }
    home.save(ballot(5, Some(Machine::A), false)).unwrap();
    home.save(ballot(6, None, false)).unwrap();
    home.save(ballot(6, Some(Machine::C), false)).unwrap();
    home.save(ballot(7, Some(Machine::B), false)).unwrap();
}

#[test]
fn a_damaged_ballot_can_be_replaced() {
    let home = Home::new();
    fs::write(home.path(), b"rubbish").unwrap();
    home.save(ballot(1, None, true)).unwrap();
    assert_eq!(home.load(), Loaded::Good(ballot(1, None, true)));
}

#[test]
fn what_an_interrupted_save_left_behind_is_replaced_whole() {
    let home = Home::new();
    fs::write(home.folder.path().join("ballot.new"), vec![9; 500]).unwrap();
    home.save(ballot(3, None, false)).unwrap();
    assert_eq!(home.load(), Loaded::Good(ballot(3, None, false)));
}

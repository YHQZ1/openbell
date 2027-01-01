use std::io::ErrorKind;

use openbell_exchange::peer::{
    Entry, Frame, FrameError, Hello, MOST_IN_A_FRAME, State, read_frame,
};
use openbell_raft::{Append, Appended, Batch, Id, Mark, Message, Proof};

fn raft(message: Message) -> Frame {
    Frame::Raft {
        message,
        day: 0,
        entries: Vec::new(),
    }
}

fn entry(time: u64, bytes: &[u8]) -> Entry {
    Entry {
        time,
        bytes: bytes.to_vec(),
    }
}

fn append(batch: Option<Batch>, entries: Vec<Entry>) -> Frame {
    Frame::Raft {
        message: Message::Append(Append {
            term: 5,
            round: 900,
            previous: Mark {
                term: 4,
                number: 70,
            },
            batch,
            committed: 69,
            proof: Some(Proof {
                nonce: u64::MAX,
                end: 71,
                third_is_sure: true,
            }),
        }),
        day: batch.map_or(0, |_| 20_270_104),
        entries,
    }
}

fn two_entries() -> Frame {
    let batch = Batch {
        term: 5,
        first: 71,
        count: 2,
    };
    append(Some(batch), vec![entry(8, b"one"), entry(9, b"")])
}

fn every_kind() -> Vec<Frame> {
    vec![
        Frame::Hello(Hello {
            machine: Id::C,
            rules: 3,
            setup: [9; 32],
        }),
        raft(Message::AskVote {
            term: 6,
            trial: true,
            last: Mark {
                term: 5,
                number: 72,
            },
            candidacy: 11,
        }),
        raft(Message::Vote {
            term: 6,
            trial: false,
            granted: true,
            sure: false,
            candidacy: 11,
        }),
        two_entries(),
        append(None, Vec::new()),
        raft(Message::Appended(Appended {
            term: 5,
            round: 900,
            accepted: false,
            through: 70,
            sure: true,
            nonce: 12,
        })),
        Frame::Check {
            term: 5,
            clock: 1_800_000_000_000_000_000,
            state: Some(State {
                number: 70,
                fingerprint: 0xfeed,
            }),
        },
        Frame::Check {
            term: 5,
            clock: 1,
            state: None,
        },
    ]
}

fn body(frame: &Frame) -> Vec<u8> {
    let mut bytes = Vec::new();
    frame.encode(&mut bytes);
    assert_eq!(
        u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize,
        bytes.len() - 4
    );
    bytes.split_off(4)
}

#[test]
fn every_frame_between_machines_is_read_back() {
    let mut stream = Vec::new();
    for frame in every_kind() {
        assert_eq!(Frame::decode(&body(&frame)), Ok(frame.clone()));
        frame.encode(&mut stream);
    }

    let mut from = &stream[..];
    let mut buffer = Vec::new();
    for frame in every_kind() {
        assert_eq!(read_frame(&mut from, &mut buffer).unwrap(), frame);
    }
    assert!(from.is_empty());
}

#[test]
fn a_frame_cut_anywhere_or_followed_by_anything_is_refused() {
    for frame in every_kind() {
        let whole = body(&frame);
        for end in 0..whole.len() {
            assert!(
                Frame::decode(&whole[..end]).is_err(),
                "{frame:?} cut at {end}"
            );
        }
        let longer = [&whole[..], &[0]].concat();
        assert_eq!(
            Frame::decode(&longer),
            Err(FrameError::TooLong),
            "{frame:?}"
        );
    }
}

#[test]
fn a_frame_with_a_value_that_cannot_be_is_refused() {
    let changed = |frame: &Frame, at: usize, value: u8| {
        let mut bytes = body(frame);
        bytes[at] = value;
        Frame::decode(&bytes)
    };
    let frames = every_kind();

    assert_eq!(changed(&frames[0], 0, 9), Err(FrameError::UnknownKind(9)));
    assert_eq!(changed(&frames[0], 1, b'X'), Err(FrameError::NotAPeer));
    assert_eq!(
        changed(&frames[0], 10, 2),
        Err(FrameError::UnknownVersion(2))
    );
    assert_eq!(changed(&frames[0], 11, 3), Err(FrameError::BadValue));
    assert_eq!(changed(&frames[1], 9, 2), Err(FrameError::BadValue));
}

#[test]
fn a_batch_must_match_its_entries_and_keep_to_the_limits() {
    let batch = |term, first, count| Some(Batch { term, first, count });
    let one = |time| vec![entry(time, b"x")];
    let refused = |frame: Frame| Frame::decode(&body(&frame));

    for (frame, what) in [
        (append(batch(0, 71, 1), one(8)), "no term"),
        (append(batch(5, 71, 0), Vec::new()), "no entries"),
        (append(batch(5, u64::MAX, 2), Vec::new()), "no last number"),
        (
            append(batch(5, 71, 2), vec![entry(9, b"a"), entry(8, b"b")]),
            "time goes back",
        ),
        (
            append(batch(5, 71, 1), vec![entry(8, &[0; 64 * 1024 + 1])]),
            "an entry too large",
        ),
        (
            append(batch(5, 71, 64), vec![entry(8, &[0; 64 * 1024 - 11]); 64]),
            "a batch too large",
        ),
    ] {
        assert_eq!(refused(frame), Err(FrameError::BadBatch), "{what}");
    }
    let largest = append(batch(5, 71, 64), vec![entry(8, &[0; 64 * 1024 - 12]); 64]);
    assert_eq!(refused(largest.clone()), Ok(largest));
    assert_eq!(
        refused(append(batch(5, 71, 2), one(8))),
        Err(FrameError::TooShort)
    );
}

#[test]
fn a_length_beyond_the_limit_is_refused_before_anything_is_read() {
    let length = (MOST_IN_A_FRAME as u32 + 1).to_be_bytes();
    let mut buffer = Vec::new();

    let error = read_frame(&mut &length[..], &mut buffer).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(buffer.capacity(), 0);
}

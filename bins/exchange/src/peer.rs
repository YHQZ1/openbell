use std::fmt;
use std::io::{self, Read};

use openbell_raft::{Append, Appended, Batch, Id, Mark, Message, Proof};
use openbell_sequencer::{MAX_BATCH, MAX_ENTRY};

pub const VERSION: u16 = 1;
pub const MOST_IN_A_FRAME: usize = MAX_BATCH + 1_024;

const MAGIC: [u8; 8] = *b"OBELPEER";
const LENGTH: usize = 4;
const ENTRY_HEADER: usize = 12;

const HELLO: u8 = 1;
const ASK_VOTE: u8 = 2;
const VOTE: u8 = 3;
const APPEND: u8 = 4;
const APPENDED: u8 = 5;
const CHECK: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hello {
    pub machine: Id,
    pub rules: u32,
    pub setup: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub number: u64,
    pub fingerprint: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub time: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Hello(Hello),
    Raft {
        message: Message,
        day: u32,
        entries: Vec<Entry>,
    },
    Check {
        term: u64,
        clock: u64,
        state: Option<State>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    TooShort,
    TooLong,
    UnknownKind(u8),
    UnknownVersion(u16),
    NotAPeer,
    BadValue,
    BadBatch,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::TooShort => f.write_str("a frame ends too early"),
            Self::TooLong => f.write_str("a frame is longer than it should be"),
            Self::UnknownKind(kind) => write!(f, "unknown kind of frame {kind}"),
            Self::UnknownVersion(version) => write!(
                f,
                "it speaks version {version} between machines, and this one speaks {VERSION}"
            ),
            Self::NotAPeer => f.write_str("it is not another machine of an exchange"),
            Self::BadValue => f.write_str("a frame holds a value that cannot be"),
            Self::BadBatch => f.write_str("a batch does not match its entries"),
        }
    }
}

impl std::error::Error for FrameError {}

impl Frame {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hello(hello) => framed(out, HELLO, |out| {
                out.extend_from_slice(&MAGIC);
                out.extend_from_slice(&VERSION.to_be_bytes());
                out.push(machine_byte(hello.machine));
                out.extend_from_slice(&hello.rules.to_be_bytes());
                out.extend_from_slice(&hello.setup);
            }),
            Self::Raft {
                message,
                day,
                entries,
            } => encode_raft(
                out,
                *message,
                *day,
                entries.iter().map(|entry| (entry.time, &entry.bytes[..])),
            ),
            Self::Check { term, clock, state } => framed(out, CHECK, |out| {
                put(out, [*term, *clock]);
                out.push(u8::from(state.is_some()));
                if let Some(state) = state {
                    put(out, [state.number, state.fingerprint]);
                }
            }),
        }
    }

    pub fn decode(body: &[u8]) -> Result<Self, FrameError> {
        let mut input = Input(body);
        let frame = match input.byte()? {
            HELLO => {
                if input.array()? != MAGIC {
                    return Err(FrameError::NotAPeer);
                }
                let version = u16::from_be_bytes(input.array()?);
                if version != VERSION {
                    return Err(FrameError::UnknownVersion(version));
                }
                Self::Hello(Hello {
                    machine: input.machine()?,
                    rules: u32::from_be_bytes(input.array()?),
                    setup: input.array()?,
                })
            }
            ASK_VOTE => raft(Message::AskVote {
                term: input.u64()?,
                trial: input.flag()?,
                last: input.mark()?,
                candidacy: input.u64()?,
            }),
            VOTE => raft(Message::Vote {
                term: input.u64()?,
                trial: input.flag()?,
                granted: input.flag()?,
                sure: input.flag()?,
                candidacy: input.u64()?,
            }),
            APPEND => input.append()?,
            APPENDED => raft(Message::Appended(Appended {
                term: input.u64()?,
                round: input.u64()?,
                accepted: input.flag()?,
                through: input.u64()?,
                sure: input.flag()?,
                nonce: input.u64()?,
            })),
            CHECK => Self::Check {
                term: input.u64()?,
                clock: input.u64()?,
                state: if input.flag()? {
                    Some(State {
                        number: input.u64()?,
                        fingerprint: input.u64()?,
                    })
                } else {
                    None
                },
            },
            kind => return Err(FrameError::UnknownKind(kind)),
        };
        if input.0.is_empty() {
            Ok(frame)
        } else {
            Err(FrameError::TooLong)
        }
    }
}

pub fn encode_raft<'a>(
    out: &mut Vec<u8>,
    message: Message,
    day: u32,
    entries: impl Iterator<Item = (u64, &'a [u8])>,
) {
    match message {
        Message::AskVote {
            term,
            trial,
            last,
            candidacy,
        } => framed(out, ASK_VOTE, |out| {
            put(out, [term]);
            out.push(u8::from(trial));
            put(out, [last.term, last.number, candidacy]);
        }),
        Message::Vote {
            term,
            trial,
            granted,
            sure,
            candidacy,
        } => framed(out, VOTE, |out| {
            put(out, [term]);
            out.extend([trial, granted, sure].map(u8::from));
            put(out, [candidacy]);
        }),
        Message::Append(append) => framed(out, APPEND, |out| {
            put(
                out,
                [
                    append.term,
                    append.round,
                    append.previous.term,
                    append.previous.number,
                    append.committed,
                ],
            );
            out.push(u8::from(append.proof.is_some()));
            if let Some(proof) = append.proof {
                put(out, [proof.nonce, proof.end]);
                out.push(u8::from(proof.third_is_sure));
            }
            out.push(u8::from(append.batch.is_some()));
            if let Some(batch) = append.batch {
                put(out, [batch.term, batch.first]);
                out.extend_from_slice(&batch.count.to_be_bytes());
                out.extend_from_slice(&day.to_be_bytes());
                for (time, bytes) in entries {
                    put(out, [time]);
                    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                    out.extend_from_slice(bytes);
                }
            }
        }),
        Message::Appended(reply) => framed(out, APPENDED, |out| {
            put(out, [reply.term, reply.round]);
            out.push(u8::from(reply.accepted));
            put(out, [reply.through]);
            out.push(u8::from(reply.sure));
            put(out, [reply.nonce]);
        }),
    }
}

pub fn read_frame(from: &mut impl Read, body: &mut Vec<u8>) -> io::Result<Frame> {
    let mut length = [0; LENGTH];
    from.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MOST_IN_A_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            FrameError::TooLong,
        ));
    }
    body.resize(length, 0);
    from.read_exact(body)?;
    Frame::decode(body).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn framed(out: &mut Vec<u8>, kind: u8, write: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; LENGTH]);
    out.push(kind);
    write(out);
    let length = (out.len() - start - LENGTH) as u32;
    out[start..start + LENGTH].copy_from_slice(&length.to_be_bytes());
}

fn put<const N: usize>(out: &mut Vec<u8>, numbers: [u64; N]) {
    for number in numbers {
        out.extend_from_slice(&number.to_be_bytes());
    }
}

fn machine_byte(machine: Id) -> u8 {
    match machine {
        Id::A => 0,
        Id::B => 1,
        Id::C => 2,
    }
}

fn raft(message: Message) -> Frame {
    Frame::Raft {
        message,
        day: 0,
        entries: Vec::new(),
    }
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], FrameError> {
        let (taken, rest) = self
            .0
            .split_at_checked(length)
            .ok_or(FrameError::TooShort)?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], FrameError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn byte(&mut self) -> Result<u8, FrameError> {
        Ok(self.array::<1>()?[0])
    }

    fn u64(&mut self) -> Result<u64, FrameError> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    fn flag(&mut self) -> Result<bool, FrameError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(FrameError::BadValue),
        }
    }

    fn machine(&mut self) -> Result<Id, FrameError> {
        Id::ALL
            .get(usize::from(self.byte()?))
            .copied()
            .ok_or(FrameError::BadValue)
    }

    fn mark(&mut self) -> Result<Mark, FrameError> {
        Ok(Mark {
            term: self.u64()?,
            number: self.u64()?,
        })
    }

    fn append(&mut self) -> Result<Frame, FrameError> {
        let term = self.u64()?;
        let round = self.u64()?;
        let previous = self.mark()?;
        let committed = self.u64()?;
        let proof = if self.flag()? {
            Some(Proof {
                nonce: self.u64()?,
                end: self.u64()?,
                third_is_sure: self.flag()?,
            })
        } else {
            None
        };
        let batch = if self.flag()? {
            Some(Batch {
                term: self.u64()?,
                first: self.u64()?,
                count: u32::from_be_bytes(self.array()?),
            })
        } else {
            None
        };
        let (day, entries) = match batch {
            Some(batch) => {
                let day = u32::from_be_bytes(self.array()?);
                (day, self.entries(batch)?)
            }
            None => (0, Vec::new()),
        };
        Ok(Frame::Raft {
            message: Message::Append(Append {
                term,
                round,
                previous,
                batch,
                committed,
                proof,
            }),
            day,
            entries,
        })
    }

    fn entries(&mut self, batch: Batch) -> Result<Vec<Entry>, FrameError> {
        if batch.term == 0 || batch.last().is_none() {
            return Err(FrameError::BadBatch);
        }
        let mut entries = Vec::new();
        let mut size = 0;
        let mut latest = 0;
        for _ in 0..batch.count {
            let time = self.u64()?;
            let length = u32::from_be_bytes(self.array()?) as usize;
            size += ENTRY_HEADER + length.min(MAX_BATCH);
            if length > MAX_ENTRY || size > MAX_BATCH || time < latest {
                return Err(FrameError::BadBatch);
            }
            latest = time;
            entries.push(Entry {
                time,
                bytes: self.take(length)?.to_vec(),
            });
        }
        Ok(entries)
    }
}

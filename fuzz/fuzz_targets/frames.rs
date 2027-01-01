#![no_main]

use std::io::{self, Read};

use libfuzzer_sys::fuzz_target;
use openbell_protocol::frame::FrameReader;

fuzz_target!(|input: &[u8]| {
    let Some((&pattern, stream)) = input.split_first() else {
        return;
    };
    let (frames, ends_cleanly) = split(stream);
    check(stream, &frames, ends_cleanly);
    check(Trickle::new(stream, pattern), &frames, ends_cleanly);
});

fn split(mut rest: &[u8]) -> (Vec<&[u8]>, bool) {
    let mut frames = Vec::new();
    while let [high, low, tail @ ..] = rest {
        let len = usize::from(*high) * 256 + usize::from(*low);
        let Some((frame, after)) = tail.split_at_checked(len) else {
            return (frames, false);
        };
        frames.push(frame);
        rest = after;
    }
    (frames, rest.is_empty())
}

fn check(source: impl Read, frames: &[&[u8]], ends_cleanly: bool) {
    let mut reader = FrameReader::new(source);
    for &frame in frames {
        assert_eq!(reader.next_frame().expect("a whole frame"), Some(frame));
    }
    match reader.next_frame() {
        Ok(None) => assert!(ends_cleanly, "a cut off stream ended cleanly"),
        Ok(Some(frame)) => panic!("unexpected extra frame of {} bytes", frame.len()),
        Err(error) => {
            assert!(!ends_cleanly, "a whole stream failed: {error}");
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        }
    }
}

struct Trickle<'a> {
    rest: &'a [u8],
    largest: usize,
    interrupts: bool,
    calls: usize,
}

impl<'a> Trickle<'a> {
    fn new(rest: &'a [u8], pattern: u8) -> Self {
        Self {
            rest,
            largest: usize::from(pattern & 0x0f) + 1,
            interrupts: pattern & 0x80 != 0,
            calls: 0,
        }
    }
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.interrupts && self.calls % 2 == 1 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let size = (self.calls % self.largest + 1)
            .min(buf.len())
            .min(self.rest.len());
        let (piece, rest) = self.rest.split_at(size);
        buf[..size].copy_from_slice(piece);
        self.rest = rest;
        Ok(size)
    }
}

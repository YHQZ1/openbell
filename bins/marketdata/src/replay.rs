use std::io::{self, Read};

use openbell_protocol::frame::FrameReader;
use openbell_protocol::itch::{self, Message};
use openbell_replay::{Market, Trade};

use crate::wire::End;

pub(crate) struct Replay<R> {
    frames: Option<FrameReader<R>>,
    next: Option<Message>,
    market: Market,
    end: Option<End>,
    unreadable: u64,
}

impl<R: Read> Replay<R> {
    pub(crate) fn new(source: io::Result<R>) -> Self {
        let (frames, end) = match source {
            Ok(source) => (Some(FrameReader::new(source)), None),
            Err(error) => (None, Some(ending(&error))),
        };
        Self {
            frames,
            next: None,
            market: Market::default(),
            end,
            unreadable: 0,
        }
    }

    pub(crate) fn peek(&mut self) -> Option<&Message> {
        while self.next.is_none() && self.end.is_none() {
            match self.frames.as_mut()?.next_frame() {
                Ok(Some(frame)) => match itch::parse(frame) {
                    Ok(message) => self.next = Some(message),
                    Err(_) => self.unreadable += 1,
                },
                Ok(None) => self.end = Some(End::Complete),
                Err(error) => self.end = Some(ending(&error)),
            }
        }
        self.next.as_ref()
    }

    pub(crate) fn apply(&mut self) -> Option<(Message, Option<Trade>)> {
        self.peek()?;
        let message = self.next.take()?;
        let trade = self.market.apply(&message);
        Some((message, trade))
    }

    pub(crate) fn market(&self) -> &Market {
        &self.market
    }

    pub(crate) fn end(&self) -> Option<End> {
        self.end
    }

    pub(crate) fn faults(&self) -> u64 {
        let refused = self.market.stats().refused.values();
        self.unreadable + refused.map(|refused| refused.count).sum::<u64>()
    }
}

fn ending(error: &io::Error) -> End {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        End::CutOff
    } else {
        End::Failed
    }
}

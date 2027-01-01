#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Id {
    A,
    B,
    C,
}

impl Id {
    pub const ALL: [Self; 3] = [Self::A, Self::B, Self::C];

    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }

    #[must_use]
    pub fn others(self) -> [Self; 2] {
        match self {
            Self::A => [Self::B, Self::C],
            Self::B => [Self::A, Self::C],
            Self::C => [Self::A, Self::B],
        }
    }

    pub(crate) fn third(self, other: Self) -> Self {
        let [first, second] = self.others();
        if first == other { second } else { first }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mark {
    pub term: u64,
    pub number: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Batch {
    pub term: u64,
    pub first: u64,
    pub count: u32,
}

impl Batch {
    #[must_use]
    pub fn last(self) -> Option<u64> {
        let after_first = u64::from(self.count).checked_sub(1)?;
        self.first.checked_add(after_first)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ballot {
    pub term: u64,
    pub vote: Option<Id>,
    pub unsure: bool,
}

impl Ballot {
    pub const LOST: Self = Self {
        term: 0,
        vote: None,
        unsure: true,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Proof {
    pub nonce: u64,
    pub end: u64,
    pub third_is_sure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Message {
    AskVote {
        term: u64,
        trial: bool,
        last: Mark,
        candidacy: u64,
    },
    Vote {
        term: u64,
        trial: bool,
        granted: bool,
        sure: bool,
        candidacy: u64,
    },
    Append(Append),
    Appended(Appended),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Append {
    pub term: u64,
    pub round: u64,
    pub previous: Mark,
    pub batch: Option<Batch>,
    pub committed: u64,
    pub proof: Option<Proof>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Appended {
    pub term: u64,
    pub round: u64,
    pub accepted: bool,
    pub through: u64,
    pub sure: bool,
    pub nonce: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Empty,
    Waiting,
    Received,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    SaveBallot {
        ballot: Ballot,
        ticket: u64,
    },
    Remove {
        from: u64,
        ticket: u64,
    },
    Save {
        batch: Batch,
        source: Source,
        ticket: u64,
    },
    Send {
        to: Id,
        message: Message,
    },
    Committed {
        through: u64,
    },
    Leading(bool),
}

use openbell_raft::Id;

use crate::random::Random;

pub(crate) struct Weather {
    pub(crate) lost: u64,
    pub(crate) repeated: u64,
    pub(crate) late: u64,
    pub(crate) failed_write: u64,
    pub(crate) slow_disk: u64,
    pub(crate) between_faults: u64,
    pub(crate) sudden_death: u64,
}

impl Weather {
    pub(crate) fn new(random: &mut Random) -> Self {
        Self {
            lost: [0, 100, 20, 6][random.below(4) as usize],
            repeated: [0, 50, 10, 5][random.below(4) as usize],
            late: [0, 100, 30, 8][random.below(4) as usize],
            failed_write: [0, 0, 500, 100][random.below(4) as usize],
            slow_disk: [3, 8, 30, 120][random.below(4) as usize],
            between_faults: [20, 60, 200, 700][random.below(4) as usize],
            sudden_death: [0, 0, 400, 60][random.below(4) as usize],
        }
    }

    pub(crate) fn calm() -> Self {
        Self {
            lost: 0,
            repeated: 0,
            late: 0,
            failed_write: 0,
            slow_disk: 3,
            between_faults: 0,
            sudden_death: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Fault {
    Kill(Id),
    Restart(Id),
    PowerCutAll,
    Freeze(Id),
    Thaw(Id),
    Isolate(Id),
    CutLink(Id, Id),
    Heal,
    Clock(Id),
    Damage(Id),
    KillLeader,
    IsolateLeader,
    Echo(Id),
}

impl Fault {
    pub(crate) fn pick(random: &mut Random) -> Self {
        let id = Id::ALL[random.below(3) as usize];
        let other = id.others()[random.below(2) as usize];
        match random.below(36) {
            0..=2 => Self::Kill(id),
            3..=7 => Self::Restart(id),
            8 => Self::PowerCutAll,
            9..=10 => Self::Freeze(id),
            11..=12 => Self::Thaw(id),
            13..=14 => Self::Isolate(id),
            15..=16 => Self::CutLink(id, other),
            17..=19 => Self::Heal,
            20 => Self::Clock(id),
            21..=23 => Self::Damage(id),
            24..=26 => Self::KillLeader,
            27..=30 => Self::IsolateLeader,
            _ => Self::Echo(id),
        }
    }
}

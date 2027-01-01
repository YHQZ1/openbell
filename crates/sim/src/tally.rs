#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub milliseconds: u64,
    pub steps: u64,
    pub committed: u64,
    pub confirmed: u64,
    pub leaderships: u64,
    pub kills: u64,
    pub power_cuts: u64,
    pub failed_writes: u64,
    pub damaged: u64,
    pub sure_again: u64,
    pub removed: u64,
    pub one_left_dead: u64,
}

impl Tally {
    pub fn add(&mut self, other: &Self) {
        self.milliseconds += other.milliseconds;
        self.steps += other.steps;
        self.committed += other.committed;
        self.confirmed += other.confirmed;
        self.leaderships += other.leaderships;
        self.kills += other.kills;
        self.power_cuts += other.power_cuts;
        self.failed_writes += other.failed_writes;
        self.damaged += other.damaged;
        self.sure_again += other.sure_again;
        self.removed += other.removed;
        self.one_left_dead += other.one_left_dead;
    }
}

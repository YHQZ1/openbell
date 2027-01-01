pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    pub fn between(&mut self, low: i64, high: i64) -> i64 {
        let choices = u64::try_from(high - low).map_or(1, |span| span + 1);
        low + i64::try_from(self.next_u64() % choices).unwrap_or(0)
    }

    pub fn one_in(&mut self, chances: u64) -> bool {
        self.next_u64().is_multiple_of(chances)
    }
}

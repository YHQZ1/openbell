const HIGHEST: u64 = 1_999_999_900;
const ONE_DOLLAR: u64 = 10_000;
const ONE_CENT: u64 = 100;

fn tick(price: u64) -> u64 {
    if price >= ONE_DOLLAR { ONE_CENT } else { 1 }
}

#[must_use]
pub fn buy_limit(best_ask: u64) -> u64 {
    let limit = best_ask.saturating_mul(105) / 100;
    let whole = limit
        .checked_rem(tick(limit))
        .map_or(limit, |over| limit.saturating_sub(over));
    whole.min(HIGHEST)
}

#[must_use]
pub fn sell_limit(best_bid: u64) -> u64 {
    let limit = best_bid.saturating_mul(95).div_ceil(100);
    let step = tick(limit);
    limit.div_ceil(step).saturating_mul(step).min(HIGHEST)
}

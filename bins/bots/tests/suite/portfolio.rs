use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, TimeInForce};

use crate::support::{
    accepted, canceled, executed, portfolio, prevented, rejected, replaced, stock,
};

const PRICE: u64 = 1_000_000;

fn buy(held: &mut openbell_bots::Portfolio, shares: u32, price: u64) -> Option<Inbound> {
    held.enter(stock(), Side::Buy, shares, price, TimeInForce::Day)
}

fn sell(held: &mut openbell_bots::Portfolio, shares: u32, price: u64) -> Option<Inbound> {
    held.enter(stock(), Side::Sell, shares, price, TimeInForce::Day)
}

fn number(request: Option<Inbound>) -> u32 {
    match request {
        Some(Inbound::Enter(order)) => order.user_ref,
        Some(Inbound::Replace(order)) => order.user_ref,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_order_not_yet_answered_already_holds_its_money() {
    let mut held = portfolio(100 * PRICE, 0);
    assert!(buy(&mut held, 60, PRICE).is_some());
    assert_eq!(held.free_cash(), 40 * PRICE);
    assert!(buy(&mut held, 41, PRICE).is_none());
    assert!(buy(&mut held, 40, PRICE).is_some());
    assert!(buy(&mut held, 1, PRICE).is_none());
}

#[test]
fn an_order_not_yet_answered_already_holds_its_shares() {
    let mut held = portfolio(0, 100);
    assert!(sell(&mut held, 60, PRICE).is_some());
    assert!(sell(&mut held, 41, PRICE).is_none());
    assert!(sell(&mut held, 40, PRICE).is_some());
    assert_eq!(held.free_shares(stock()), 0);
}

#[test]
fn a_waiting_order_still_holds_its_money_once_accepted() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 60, PRICE);
    held.hear(&accepted(1, Side::Buy, 60, PRICE)).unwrap();
    assert!(held.unanswered().is_empty());
    assert_eq!(held.free_cash(), 40 * PRICE);
    held.hear(&canceled(1, 60)).unwrap();
    assert_eq!(held.free_cash(), 100 * PRICE);
    assert!(held.orders().is_empty());
}

#[test]
fn a_fill_at_a_better_price_pays_that_price_and_frees_the_rest() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 60, PRICE);
    held.hear(&accepted(1, Side::Buy, 60, PRICE)).unwrap();
    held.hear(&executed(1, 10, PRICE / 2)).unwrap();
    assert_eq!(held.cash(), 95 * PRICE);
    assert_eq!(held.shares(stock()), 10);
    assert_eq!(held.free_cash(), 45 * PRICE);
}

#[test]
fn a_sale_brings_cash_and_takes_shares() {
    let mut held = portfolio(0, 100);
    sell(&mut held, 60, PRICE);
    held.hear(&accepted(1, Side::Sell, 60, PRICE)).unwrap();
    held.hear(&executed(1, 60, PRICE)).unwrap();
    assert_eq!((held.cash(), held.shares(stock())), (60 * PRICE, 40));
    assert!(held.orders().is_empty());
}

#[test]
fn self_trade_prevention_and_rejection_free_what_was_held() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 60, PRICE);
    held.hear(&accepted(1, Side::Buy, 60, PRICE)).unwrap();
    held.hear(&prevented(1, 60)).unwrap();
    buy(&mut held, 100, PRICE);
    held.hear(&rejected(2)).unwrap();
    assert_eq!(held.free_cash(), 100 * PRICE);
    assert!(held.unanswered().is_empty());
}

#[test]
fn a_replacement_counts_what_already_filled_and_holds_only_the_extra() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 50, PRICE);
    held.hear(&accepted(1, Side::Buy, 50, PRICE)).unwrap();
    held.hear(&executed(1, 20, PRICE)).unwrap();

    let Some(Inbound::Replace(request)) = held.replace(1, 40, PRICE) else {
        panic!("no replacement");
    };
    assert_eq!((request.orig_user_ref, request.user_ref), (1, 2));
    assert_eq!(request.quantity, 60);
    assert_eq!(held.free_cash(), 40 * PRICE);

    held.hear(&replaced(1, 2, Side::Buy, 40, PRICE)).unwrap();
    assert_eq!(held.orders()[&2].filled, 20);
    assert_eq!(held.orders()[&2].open, 40);
    assert!(!held.orders().contains_key(&1));
    assert_eq!(held.free_cash(), 40 * PRICE);
}

#[test]
fn a_replacement_may_use_what_the_original_holds_but_no_more() {
    let mut held = portfolio(100 * PRICE, 100);
    buy(&mut held, 60, PRICE);
    held.hear(&accepted(1, Side::Buy, 60, PRICE)).unwrap();
    assert!(held.replace(1, 101, PRICE).is_none());
    assert!(held.replace(1, 100, PRICE).is_some());
    assert_eq!(held.free_cash(), 0);

    sell(&mut held, 60, PRICE);
    held.hear(&accepted(3, Side::Sell, 60, PRICE)).unwrap();
    assert!(held.replace(3, 101, PRICE).is_none());
    assert!(held.replace(3, 100, PRICE).is_some());
    assert_eq!(held.free_shares(stock()), 0);
}

#[test]
fn a_replacement_overtaken_by_fills_is_forgotten() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 30, PRICE);
    held.hear(&accepted(1, Side::Buy, 30, PRICE)).unwrap();
    held.replace(1, 30, PRICE + 100);
    held.cancel(1);
    held.hear(&executed(1, 30, PRICE)).unwrap();
    assert!(held.unanswered().is_empty());
    assert_eq!(held.free_cash(), held.cash());
    assert_eq!(number(buy(&mut held, 1, PRICE)), 3);
}

#[test]
fn an_order_with_a_request_on_the_way_is_left_alone() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 30, PRICE);
    held.hear(&accepted(1, Side::Buy, 30, PRICE)).unwrap();
    assert!(held.cancel(1).is_some());
    assert!(held.cancel(1).is_none());
    assert!(held.replace(1, 10, PRICE).is_none());
    assert!(held.working(stock(), Side::Buy).is_empty());
}

#[test]
fn replies_heard_after_a_restart_rebuild_the_same_books_and_the_next_number() {
    let mut held = portfolio(100 * PRICE, 100);
    held.hear(&accepted(7, Side::Sell, 40, PRICE)).unwrap();
    held.hear(&executed(7, 10, PRICE)).unwrap();
    held.hear(&rejected(9)).unwrap();
    assert_eq!((held.cash(), held.shares(stock())), (110 * PRICE, 90));
    assert_eq!(held.free_shares(stock()), 60);
    assert_eq!(number(buy(&mut held, 1, PRICE)), 10);
}

#[test]
fn a_reply_that_cannot_be_true_is_an_error() {
    let mut held = portfolio(0, 0);
    assert!(held.hear(&executed(1, 1, PRICE)).is_err());
    held.hear(&accepted(1, Side::Sell, 5, PRICE)).unwrap();
    assert!(held.hear(&executed(1, 5, PRICE)).is_err());
    assert!(held.hear(&canceled(1, 6)).is_err());
}

#[test]
fn a_cheaper_replacement_still_allows_for_the_old_order_filling_first() {
    let mut held = portfolio(100 * PRICE, 0);
    buy(&mut held, 50, PRICE);
    held.hear(&accepted(1, Side::Buy, 50, PRICE)).unwrap();

    assert!(held.replace(1, 151, PRICE / 2).is_none());
    assert!(held.replace(1, 100, PRICE / 2).is_some());
    assert_eq!(held.free_cash(), 25 * PRICE);

    held.hear(&executed(1, 49, PRICE)).unwrap();
    assert_eq!(held.free_cash(), 25 * PRICE);
}

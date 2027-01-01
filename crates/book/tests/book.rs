use openbell_book::{Book, BookError, Level, Order};
use openbell_protocol::itch::{Price, Side};

fn order(id: u64, side: Side, price: u32, shares: u32) -> Order {
    Order {
        id,
        side,
        price: Price(price),
        shares,
    }
}

fn level(price: u32, shares: u64) -> Level {
    Level {
        price: Price(price),
        shares,
    }
}

fn book(orders: &[Order]) -> Book {
    let mut book = Book::default();
    for &order in orders {
        book.add(order).unwrap();
    }
    book
}

fn ids(book: &Book, side: Side) -> Vec<u64> {
    book.orders(side).map(|order| order.id).collect()
}

#[test]
fn an_empty_book_has_no_prices() {
    let book = Book::default();
    assert_eq!(book.best_bid(), None);
    assert_eq!(book.best_ask(), None);
    assert_eq!(book.first(Side::Buy), None);
    assert_eq!(book.first(Side::Sell), None);
}

#[test]
fn the_first_order_is_the_oldest_at_the_best_price() {
    let mut book = book(&[
        order(1, Side::Buy, 100, 10),
        order(2, Side::Buy, 101, 20),
        order(3, Side::Buy, 101, 30),
        order(4, Side::Sell, 201, 40),
        order(5, Side::Sell, 200, 50),
        order(6, Side::Sell, 200, 60),
    ]);
    assert_eq!(book.first(Side::Buy), Some(order(2, Side::Buy, 101, 20)));
    assert_eq!(book.first(Side::Sell), Some(order(5, Side::Sell, 200, 50)));

    book.delete(2).unwrap();
    book.delete(5).unwrap();
    assert_eq!(book.first(Side::Buy), Some(order(3, Side::Buy, 101, 30)));
    assert_eq!(book.first(Side::Sell), Some(order(6, Side::Sell, 200, 60)));

    book.delete(3).unwrap();
    book.delete(6).unwrap();
    assert_eq!(book.first(Side::Buy), Some(order(1, Side::Buy, 100, 10)));
    assert_eq!(book.first(Side::Sell), Some(order(4, Side::Sell, 201, 40)));
}

#[test]
fn best_prices_and_depth() {
    let book = book(&[
        order(1, Side::Buy, 1_999_900, 900),
        order(2, Side::Buy, 2_000_000, 150),
        order(3, Side::Buy, 2_000_000, 250),
        order(4, Side::Sell, 2_000_300, 500),
        order(5, Side::Sell, 2_000_200, 300),
    ]);
    assert_eq!(book.best_bid(), Some(level(2_000_000, 400)));
    assert_eq!(book.best_ask(), Some(level(2_000_200, 300)));
    assert!(
        book.depth(Side::Buy)
            .eq([level(2_000_000, 400), level(1_999_900, 900)])
    );
    assert!(
        book.depth(Side::Sell)
            .eq([level(2_000_200, 300), level(2_000_300, 500)])
    );
}

#[test]
fn one_price_can_hold_more_shares_than_one_order_can() {
    let book = book(&[
        order(1, Side::Buy, 100, u32::MAX),
        order(2, Side::Buy, 100, u32::MAX),
    ]);
    assert_eq!(book.best_bid(), Some(level(100, 2 * u64::from(u32::MAX))));
}

#[test]
fn regression_a_better_price_goes_first_even_if_it_arrived_last() {
    let book = book(&[
        order(1, Side::Buy, 100, 10),
        order(2, Side::Buy, 101, 10),
        order(3, Side::Buy, 100, 10),
        order(4, Side::Buy, 102, 10),
        order(5, Side::Sell, 202, 10),
        order(6, Side::Sell, 201, 10),
        order(7, Side::Sell, 202, 10),
        order(8, Side::Sell, 200, 10),
    ]);
    assert_eq!(ids(&book, Side::Buy), [4, 2, 1, 3]);
    assert_eq!(ids(&book, Side::Sell), [8, 6, 5, 7]);
}

#[test]
fn regression_a_cancelled_order_is_gone_at_once() {
    let mut book = book(&[
        order(1, Side::Sell, 200, 10),
        order(2, Side::Sell, 200, 20),
        order(3, Side::Sell, 201, 30),
    ]);
    book.delete(1).unwrap();
    assert_eq!(ids(&book, Side::Sell), [2, 3]);
    assert_eq!(book.best_ask(), Some(level(200, 20)));
    assert_eq!(book.reduce(1, 1), Err(BookError::UnknownOrder(1)));

    book.reduce(2, 20).unwrap();
    assert_eq!(ids(&book, Side::Sell), [3]);
    assert_eq!(book.best_ask(), Some(level(201, 30)));
}

#[test]
fn regression_partial_fills_add_up_and_keep_the_place_in_line() {
    let mut book = book(&[order(1, Side::Buy, 100, 100), order(2, Side::Buy, 100, 50)]);
    book.reduce(1, 30).unwrap();
    book.reduce(1, 30).unwrap();
    assert!(
        book.orders(Side::Buy)
            .eq([order(1, Side::Buy, 100, 40), order(2, Side::Buy, 100, 50)])
    );
    assert_eq!(book.best_bid(), Some(level(100, 90)));
}

#[test]
fn a_replaced_order_goes_to_the_back_and_keeps_its_side() {
    let mut book = book(&[order(1, Side::Sell, 200, 10), order(2, Side::Sell, 200, 10)]);
    book.replace(1, 3, 25, Price(200)).unwrap();
    assert!(
        book.orders(Side::Sell)
            .eq([order(2, Side::Sell, 200, 10), order(3, Side::Sell, 200, 25)])
    );
    assert_eq!(book.best_bid(), None);
}

#[test]
fn regression_a_lower_order_number_goes_first_even_if_it_arrived_last() {
    let mut book = book(&[
        order(10, Side::Buy, 100, 10),
        order(30, Side::Buy, 100, 30),
        order(20, Side::Buy, 100, 20),
        order(5, Side::Buy, 100, 5),
        order(40, Side::Buy, 100, 40),
    ]);
    assert_eq!(ids(&book, Side::Buy), [5, 10, 20, 30, 40]);
    assert_eq!(book.best_bid(), Some(level(100, 105)));
    for (gone, left) in [
        (20, &[5, 10, 30, 40][..]),
        (5, &[10, 30, 40]),
        (40, &[10, 30]),
    ] {
        book.delete(gone).unwrap();
        assert_eq!(ids(&book, Side::Buy), left);
    }
}

#[test]
fn refused_changes_leave_the_book_as_it_was() {
    let orders = [order(1, Side::Buy, 100, 10), order(2, Side::Buy, 101, 20)];
    let mut book = book(&orders);
    let too_many = BookError::TooManyShares {
        order: 1,
        requested: 11,
        remaining: 10,
    };
    let refusals = [
        (
            book.add(order(1, Side::Sell, 200, 5)),
            BookError::DuplicateOrder(1),
        ),
        (
            book.add(order(3, Side::Sell, 200, 0)),
            BookError::ZeroShares(3),
        ),
        (book.reduce(9, 1), BookError::UnknownOrder(9)),
        (book.reduce(1, 0), BookError::ZeroShares(1)),
        (book.reduce(1, 11), too_many),
        (book.delete(9), BookError::UnknownOrder(9)),
        (
            book.replace(9, 3, 5, Price(100)),
            BookError::UnknownOrder(9),
        ),
        (
            book.replace(1, 2, 5, Price(100)),
            BookError::DuplicateOrder(2),
        ),
        (
            book.replace(1, 1, 5, Price(100)),
            BookError::DuplicateOrder(1),
        ),
        (book.replace(1, 3, 0, Price(100)), BookError::ZeroShares(3)),
    ];
    for (result, expected) in refusals {
        assert_eq!(result, Err(expected));
    }
    assert!(book.orders(Side::Buy).eq([orders[1], orders[0]]));
    assert!(book.depth(Side::Buy).eq([level(101, 20), level(100, 10)]));
    assert_eq!(book.best_ask(), None);
    assert_eq!(
        too_many.to_string(),
        "cannot remove 11 shares from order 1, which has 10"
    );
}

#[test]
fn a_waiting_order_can_be_looked_up_by_number() {
    let mut book = book(&[order(1, Side::Buy, 100, 10), order(2, Side::Sell, 200, 20)]);
    book.reduce(2, 5).unwrap();
    assert_eq!(book.get(2), Some(order(2, Side::Sell, 200, 15)));
    book.delete(1).unwrap();
    book.add(order(3, Side::Buy, 101, 30)).unwrap();
    assert_eq!(book.get(1), None);
    assert_eq!(book.get(3), Some(order(3, Side::Buy, 101, 30)));
}

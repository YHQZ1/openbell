use std::collections::BTreeMap;

use openbell_book::Book;
use openbell_book::hash::Fnv1a;
use openbell_protocol::itch::{Body, Message, Side, Symbol};

use crate::account::{AccountState, Holding};
use crate::command::{Account, ClientOrderId, Command, side_byte};
use crate::event::{CancelReason, Event, SetupError};

const ROUND_LOT: u32 = 100;
const START_OF_MARKET_HOURS: u8 = b'Q';
const END_OF_MARKET_HOURS: u8 = b'M';

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MarketState {
    #[default]
    NotYetOpen,
    Open,
    Closed,
}

#[derive(Debug)]
pub(crate) struct Stock {
    pub(crate) symbol: Symbol,
    pub(crate) book: Book,
    shares_deposited: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenOrder {
    pub account: Account,
    pub request: u32,
    pub locate: u16,
    pub filled: u32,
    pub client_order_id: ClientOrderId,
}

#[derive(Debug, Default)]
pub struct Engine {
    pub(crate) market: MarketState,
    pub(crate) stocks: Vec<Stock>,
    pub(crate) locates: BTreeMap<Symbol, u16>,
    pub(crate) accounts: BTreeMap<Account, AccountState>,
    pub(crate) orders: BTreeMap<u64, OpenOrder>,
    cash_deposited: u64,
    pub(crate) last_order: u64,
    pub(crate) last_match: u64,
    history: Fnv1a,
}

impl Engine {
    pub fn apply(&mut self, time: u64, command: &Command, events: &mut Vec<Event>) {
        let before = events.len();
        match *command {
            Command::Enter { .. } => self.enter(time, command, events),
            Command::Replace { .. } => self.replace(time, command, events),
            Command::Cancel {
                account,
                request,
                shares,
            } => self.cancel(time, account, request, shares, events),
            Command::Refuse {
                account,
                request,
                reason,
                client_order_id,
            } => self.refuse(time, account, request, reason, client_order_id, events),
            Command::CloseMarket => {
                let result = self.close_market(time, events);
                refused(command, result, events);
            }
            Command::AddStock { symbol } => {
                let result = self.add_stock(time, symbol, events);
                refused(command, result, events);
            }
            Command::OpenAccount { account } => {
                refused(command, self.open_account(account), events);
            }
            Command::Join { account, amount } => {
                refused(command, self.join(account, amount), events);
            }
            Command::DepositCash { account, amount } => {
                refused(command, self.deposit_cash(account, amount), events);
            }
            Command::DepositShares {
                account,
                symbol,
                shares,
            } => {
                refused(
                    command,
                    self.deposit_shares(account, symbol, shares),
                    events,
                );
            }
            Command::OpenMarket => {
                let result = self.open_market(time, events);
                refused(command, result, events);
            }
        }
        for event in &events[before..] {
            event.add_to(&mut self.history);
        }
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.market == MarketState::Open
    }

    #[must_use]
    pub fn joined(&self, account: Account) -> bool {
        self.accounts
            .get(&account)
            .is_some_and(|state| state.joined)
    }

    #[must_use]
    pub fn carry_over(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        for (&account, state) in &self.accounts {
            if !state.joined {
                continue;
            }
            commands.push(Command::Join {
                account,
                amount: state.cash.total,
            });
            for (&locate, holding) in &state.shares {
                if holding.total > 0 {
                    commands.push(Command::DepositShares {
                        account,
                        symbol: self.stock(locate).symbol,
                        shares: holding.total,
                    });
                }
            }
        }
        commands
    }

    #[must_use]
    pub fn cash(&self, account: Account) -> Option<Holding> {
        self.accounts.get(&account).map(|state| state.cash)
    }

    #[must_use]
    pub fn shares(&self, account: Account, locate: u16) -> Holding {
        self.accounts
            .get(&account)
            .and_then(|state| state.shares.get(&locate))
            .copied()
            .unwrap_or_default()
    }

    #[must_use]
    pub fn book(&self, locate: u16) -> Option<&Book> {
        let position = usize::from(locate).checked_sub(1)?;
        self.stocks.get(position).map(|stock| &stock.book)
    }

    #[must_use]
    pub fn order(&self, number: u64) -> Option<OpenOrder> {
        self.orders.get(&number).copied()
    }

    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut hash = self.history;
        hash.write(&[self.market as u8]);
        hash.write(&self.last_order.to_be_bytes());
        hash.write(&self.last_match.to_be_bytes());
        hash.write(&self.cash_deposited.to_be_bytes());
        for (locate, stock) in (1..=u16::MAX).zip(&self.stocks) {
            hash.write(b"S");
            hash.write(&locate.to_be_bytes());
            hash.write(&stock.symbol.0);
            hash.write(&stock.shares_deposited.to_be_bytes());
            for side in [Side::Buy, Side::Sell] {
                for resting in stock.book.orders(side) {
                    let open = self.orders[&resting.id];
                    hash.write(b"O");
                    hash.write(&[side_byte(side)]);
                    hash.write(&resting.id.to_be_bytes());
                    hash.write(&resting.price.0.to_be_bytes());
                    hash.write(&resting.shares.to_be_bytes());
                    hash.write(&open.account.0.to_be_bytes());
                    hash.write(&open.request.to_be_bytes());
                    hash.write(&open.filled.to_be_bytes());
                    hash.write(&open.client_order_id.0);
                }
            }
        }
        for (account, state) in &self.accounts {
            hash.write(b"A");
            hash.write(&account.0.to_be_bytes());
            if state.joined {
                hash.write(b"J");
            }
            hash.write(&state.last_request.to_be_bytes());
            add_holding(&mut hash, state.cash);
            for (locate, &holding) in &state.shares {
                hash.write(b"H");
                hash.write(&locate.to_be_bytes());
                add_holding(&mut hash, holding);
            }
        }
        hash.finish()
    }

    pub(crate) fn stock(&self, locate: u16) -> &Stock {
        &self.stocks[index(locate)]
    }

    pub(crate) fn stock_mut(&mut self, locate: u16) -> &mut Stock {
        &mut self.stocks[index(locate)]
    }

    fn add_stock(
        &mut self,
        time: u64,
        symbol: Symbol,
        events: &mut Vec<Event>,
    ) -> Result<(), SetupError> {
        if self.locates.contains_key(&symbol) {
            return Err(SetupError::StockExists);
        }
        let locate = self
            .stocks
            .len()
            .checked_add(1)
            .and_then(|next| u16::try_from(next).ok())
            .ok_or(SetupError::TooManyStocks)?;
        self.locates.insert(symbol, locate);
        self.stocks.push(Stock {
            symbol,
            book: Book::default(),
            shares_deposited: 0,
        });
        events.push(feed(
            locate,
            time,
            Body::StockDirectory {
                symbol,
                round_lot: ROUND_LOT,
            },
        ));
        Ok(())
    }

    fn open_account(&mut self, account: Account) -> Result<(), SetupError> {
        if self.accounts.contains_key(&account) {
            return Err(SetupError::AccountExists);
        }
        self.accounts.insert(account, AccountState::default());
        Ok(())
    }

    fn join(&mut self, account: Account, amount: u64) -> Result<(), SetupError> {
        if self.accounts.contains_key(&account) {
            return Err(SetupError::AccountExists);
        }
        self.cash_deposited = self
            .cash_deposited
            .checked_add(amount)
            .ok_or(SetupError::TooMuch)?;
        let mut state = AccountState {
            joined: true,
            ..AccountState::default()
        };
        state.cash.receive(amount);
        self.accounts.insert(account, state);
        Ok(())
    }

    fn deposit_cash(&mut self, account: Account, amount: u64) -> Result<(), SetupError> {
        let state = self
            .accounts
            .get_mut(&account)
            .ok_or(SetupError::UnknownAccount)?;
        self.cash_deposited = self
            .cash_deposited
            .checked_add(amount)
            .ok_or(SetupError::TooMuch)?;
        state.cash.receive(amount);
        Ok(())
    }

    fn deposit_shares(
        &mut self,
        account: Account,
        symbol: Symbol,
        shares: u64,
    ) -> Result<(), SetupError> {
        let locate = *self.locates.get(&symbol).ok_or(SetupError::UnknownStock)?;
        if !self.accounts.contains_key(&account) {
            return Err(SetupError::UnknownAccount);
        }
        let stock = self.stock_mut(locate);
        stock.shares_deposited = stock
            .shares_deposited
            .checked_add(shares)
            .ok_or(SetupError::TooMuch)?;
        self.account_mut(account)
            .shares
            .entry(locate)
            .or_default()
            .receive(shares);
        Ok(())
    }

    pub(crate) fn account_mut(&mut self, account: Account) -> &mut AccountState {
        self.accounts
            .get_mut(&account)
            .expect("the account was opened")
    }

    fn open_market(&mut self, time: u64, events: &mut Vec<Event>) -> Result<(), SetupError> {
        if self.market != MarketState::NotYetOpen {
            return Err(SetupError::MarketAlreadyOpened);
        }
        self.market = MarketState::Open;
        events.push(system_event(time, START_OF_MARKET_HOURS));
        Ok(())
    }

    fn close_market(&mut self, time: u64, events: &mut Vec<Event>) -> Result<(), SetupError> {
        if self.market != MarketState::Open {
            return Err(SetupError::MarketNotOpen);
        }
        self.market = MarketState::Closed;
        let waiting: Vec<(u64, u32)> = self
            .stocks
            .iter()
            .flat_map(|stock| {
                [Side::Buy, Side::Sell]
                    .into_iter()
                    .flat_map(|side| stock.book.orders(side))
            })
            .map(|order| (order.id, order.shares))
            .collect();
        for (number, shares) in waiting {
            self.take_off(time, number, shares, CancelReason::MarketClosed, events);
        }
        events.push(system_event(time, END_OF_MARKET_HOURS));
        Ok(())
    }
}

fn index(locate: u16) -> usize {
    usize::from(locate)
        .checked_sub(1)
        .expect("stocks are numbered from 1")
}

fn refused(command: &Command, result: Result<(), SetupError>, events: &mut Vec<Event>) {
    if let Err(reason) = result {
        events.push(Event::Refused {
            command: *command,
            reason,
        });
    }
}

fn add_holding(hash: &mut Fnv1a, holding: Holding) {
    hash.write(&holding.total.to_be_bytes());
    hash.write(&holding.set_aside.to_be_bytes());
}

pub(crate) fn feed(locate: u16, time: u64, body: Body) -> Event {
    Event::Feed(Message {
        locate,
        tracking: 0,
        timestamp: time,
        body,
    })
}

fn system_event(time: u64, code: u8) -> Event {
    feed(0, time, Body::SystemEvent { code })
}

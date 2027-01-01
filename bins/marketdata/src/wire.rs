use openbell_protocol::itch::Side;
use serde::{Deserialize, Serialize};

pub(crate) const VERSION: u32 = 1;
pub const DEPTH: usize = 32;

pub type LevelPair = (u32, u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum End {
    Complete,
    CutOff,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TakerSide {
    Buy,
    Sell,
}

impl From<Side> for TakerSide {
    fn from(side: Side) -> Self {
        match side {
            Side::Buy => Self::Buy,
            Side::Sell => Self::Sell,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeedState {
    #[default]
    Connecting,
    CatchingUp,
    Live,
    Lost,
    Broken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TradeRow {
    pub id: u64,
    pub time: u64,
    pub price: u32,
    pub shares: u32,
    pub taker: Option<TakerSide>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sample {
    pub time: u64,
    pub bids: Vec<LevelPair>,
    pub asks: Vec<LevelPair>,
    pub last: Option<u32>,
    pub bought: u64,
    pub sold: u64,
    pub hidden: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Update {
    pub time: u64,
    pub paused: bool,
    pub speed: u32,
    pub seeking: bool,
    pub ended: Option<End>,
    pub faults: u64,
    pub symbol: Option<String>,
    pub last: Option<u32>,
    pub bids: Vec<LevelPair>,
    pub asks: Vec<LevelPair>,
    pub trades: Vec<TradeRow>,
    pub samples: Vec<Sample>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    BadMessage,
    UnknownSymbol,
    Busy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Outgoing {
    Hello {
        date: Option<String>,
    },
    Instruments {
        symbols: Vec<String>,
    },
    Stock {
        symbol: String,
        trades: Vec<TradeRow>,
    },
    Update(Update),
    Feed {
        state: FeedState,
        date: Option<String>,
        reason: Option<String>,
    },
    Error {
        code: ErrorCode,
        message: &'static str,
    },
}

#[derive(Serialize)]
struct Envelope<'a> {
    v: u32,
    #[serde(flatten)]
    body: &'a Outgoing,
}

#[must_use]
pub fn encode(body: &Outgoing) -> String {
    serde_json::to_string(&Envelope { v: VERSION, body })
        .expect("messages hold only numbers, strings and lists")
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Command {
    Select { symbol: String },
    Pause { paused: bool },
    Speed { speed: u32 },
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejected(pub &'static str);

pub fn parse_command(text: &str) -> Result<Command, Rejected> {
    #[derive(Deserialize)]
    struct Version {
        v: u32,
    }
    let Version { v } = serde_json::from_str(text)
        .map_err(|_| Rejected("the message is not JSON with a version number"))?;
    if v != VERSION {
        return Err(Rejected("this server speaks version 1"));
    }
    serde_json::from_str(text)
        .map_err(|_| Rejected("the message type is unknown or a field is wrong"))
}

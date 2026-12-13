pub mod adapter;
mod core;

pub use crate::adapter::{
    MatchEngine,
    contract::Engine,
    external::{
        AmendOrder, ClientOrderId, EngineConfig, EngineConfigError, EngineEvent, IncomingOrder,
        OrderType, Trade,
    },
    logger::{Log, LogDiff, Logger, TestReport},
    public_data::{Bbo, OrderBookSnapshot, PriceLevel, PublicTrade},
};
pub use crate::core::{
    sequential::TradeId,
    types::{
        Amount, CancelReason, FixedPoint, OrderSide, Price, RejectReason, SelfTradeAction,
        TimeInForce,
    },
};

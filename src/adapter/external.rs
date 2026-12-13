use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use crate::core::types::{Amount, Price};
use crate::core::{
    sequential::TradeId,
    types::{
        CancelReason, CoreAmend, CoreConfig, CoreOrder, CoreOrderType, FixedPoint, OrderSide,
        RejectReason, SelfTradeAction, TimeInForce,
    },
};

pub type ClientOrderId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineConfigError {
    InvalidTickSize,
    InvalidLotSize,
}

impl std::fmt::Display for EngineConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineConfigError::InvalidTickSize => {
                write!(f, "tick_size must be in 1..={}", Price::MAX_ORDER)
            }
            EngineConfigError::InvalidLotSize => {
                write!(f, "lot_size must be in 1..={}", Amount::MAX_ORDER)
            }
        }
    }
}

impl std::error::Error for EngineConfigError {}

#[derive(Debug, Clone, Copy, Default)]
pub struct EngineConfig {
    pub self_trade_action: SelfTradeAction,
    pub tick_size: Option<Price>,
    pub lot_size: Option<Amount>,
}

impl EngineConfig {
    pub fn with_self_trade_action(mut self, self_trade_action: SelfTradeAction) -> Self {
        self.self_trade_action = self_trade_action;
        self
    }

    pub fn with_tick_size(mut self, tick_size: Price) -> Self {
        self.tick_size = Some(tick_size);
        self
    }

    pub fn with_lot_size(mut self, lot_size: Amount) -> Self {
        self.lot_size = Some(lot_size);
        self
    }
}

impl From<&EngineConfig> for CoreConfig {
    fn from(config: &EngineConfig) -> Self {
        CoreConfig {
            self_trade_action: config.self_trade_action,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum OrderType {
    Market,
    Limit {
        post_only: bool,
        price: Price,
        tif: TimeInForce,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingOrder {
    pub client_order_id: ClientOrderId,
    pub user_id: Uuid,
    pub side: OrderSide,
    pub amount: Amount,
    pub order_type: OrderType,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AmendOrder {
    pub client_order_id: ClientOrderId,
    pub new_amount: Option<Amount>,
    pub new_price: Option<Price>,
    pub post_only: bool,
}

pub(crate) fn validate_order_step<T: FixedPoint>(
    value: T,
    step: Option<T>,
    step_reason: RejectReason,
) -> Result<(), RejectReason> {
    if let Some(step) = step
        && value.is_valid_order()
        && !value.is_multiple_of(step)
    {
        return Err(step_reason);
    }
    Ok(())
}

pub(crate) fn to_core_order(
    order: &IncomingOrder,
    tick_size: Option<Price>,
    lot_size: Option<Amount>,
) -> Result<CoreOrder, RejectReason> {
    validate_order_step(order.amount, lot_size, RejectReason::InvalidLotSize)?;

    let order_type = match order.order_type {
        OrderType::Market => CoreOrderType::Market,
        OrderType::Limit {
            post_only,
            price,
            tif,
        } => {
            validate_order_step(price, tick_size, RejectReason::InvalidTickSize)?;
            CoreOrderType::Limit {
                price,
                tif,
                post_only,
            }
        }
    };

    Ok(CoreOrder {
        user_id: order.user_id,
        side: order.side,
        amount: order.amount,
        order_type,
    })
}

pub(crate) fn to_core_amend(
    amend: &AmendOrder,
    tick_size: Option<Price>,
    lot_size: Option<Amount>,
) -> Result<CoreAmend, RejectReason> {
    if let Some(new_amount) = amend.new_amount {
        validate_order_step(new_amount, lot_size, RejectReason::InvalidLotSize)?;
    }
    if let Some(new_price) = amend.new_price {
        validate_order_step(new_price, tick_size, RejectReason::InvalidTickSize)?;
    }

    Ok(CoreAmend {
        new_amount: amend.new_amount,
        new_price: amend.new_price,
        post_only: amend.post_only,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Trade {
    pub amount: Amount,
    pub buyer_id: Uuid,
    pub price: Price,
    pub seller_id: Uuid,
    pub trade_id: TradeId,
    pub maker_order_id: ClientOrderId,
    pub taker_order_id: ClientOrderId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineEvent {
    OrderPlaced {
        order_id: ClientOrderId,
        amount: Amount,
        price: Price,
        side: OrderSide,
    },
    OrderAmended {
        order_id: ClientOrderId,
        amount: Amount,
        price: Price,
        side: OrderSide,
    },
    TradeExecuted(Trade),
    OrderCancelled {
        order_id: ClientOrderId,
        remaining_amount: Amount,
        reason: CancelReason,
    },
    OrderRejected {
        order_id: ClientOrderId,
        reason: RejectReason,
    },
}

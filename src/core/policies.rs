use crate::core::{
    sequential::OrderId,
    storage::BookSide,
    types::{
        Amount, CoreConfig, OrderSide, Price, PriceKey, ProcessOrder, RejectReason,
        SelfTradeAction, TimeInForce,
    },
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FokPreflight {
    Ready,
    LiquidityShortage,
    SelfTrade { maker_order_id: OrderId },
}

#[derive(Debug, Clone, Copy)]
pub struct PolicyChecker {
    config: CoreConfig,
}

impl PolicyChecker {
    pub fn new(config: CoreConfig) -> Self {
        Self { config }
    }

    fn check_order_scalar<T: crate::core::types::FixedPoint>(
        value: T,
        reason: RejectReason,
    ) -> Result<(), RejectReason> {
        if !value.is_valid_order() {
            return Err(reason);
        }
        Ok(())
    }

    pub fn check_amount(&self, amount: Amount) -> Result<(), RejectReason> {
        Self::check_order_scalar(amount, RejectReason::InvalidAmount)
    }

    pub fn check_price(&self, price: Price) -> Result<(), RejectReason> {
        Self::check_order_scalar(price, RejectReason::InvalidPrice)
    }

    pub fn check_post_only_tif(
        &self,
        post_only: bool,
        tif: TimeInForce,
    ) -> Result<(), RejectReason> {
        if post_only && !matches!(tif, TimeInForce::GTC) {
            return Err(RejectReason::PostOnlyViolation);
        }
        Ok(())
    }

    pub fn check_price_match(
        &self,
        side: OrderSide,
        maker_price: Price,
        aggressor_price: Price,
        is_market: bool,
    ) -> bool {
        if is_market {
            return true;
        }
        Self::prices_cross(side, aggressor_price, maker_price)
    }

    fn prices_cross(side: OrderSide, aggressor_price: Price, maker_price: Price) -> bool {
        match side {
            OrderSide::Buy => aggressor_price >= maker_price,
            OrderSide::Sell => aggressor_price <= maker_price,
        }
    }

    pub fn check_liquidity<K: PriceKey>(
        &self,
        order: &ProcessOrder,
        book: &BookSide<K>,
    ) -> FokPreflight {
        if !matches!(order.tif, TimeInForce::FOK) {
            return FokPreflight::Ready;
        }

        let book_liquidity = match self.config.self_trade_action {
            SelfTradeAction::Allow => book.get_all_liquidity(order.price, order.amount),
            SelfTradeAction::CancelMaker => {
                book.get_non_self_liquidity(order.price, order.amount, order.user_id)
            }
            SelfTradeAction::CancelTaker | SelfTradeAction::CancelBoth => {
                let mut available = Amount::ZERO;
                for maker in book.iter() {
                    if !self.check_price_match(order.side, maker.price, order.price, false) {
                        break;
                    }
                    if maker.user_id == order.user_id {
                        return FokPreflight::SelfTrade {
                            maker_order_id: maker.order_id,
                        };
                    }
                    available += maker.amount;
                    if available >= order.amount {
                        return FokPreflight::Ready;
                    }
                }
                available
            }
        };

        if order.amount > book_liquidity {
            return FokPreflight::LiquidityShortage;
        }
        FokPreflight::Ready
    }

    pub fn check_book_cross<K: PriceKey>(
        &self,
        side: OrderSide,
        price: Price,
        book: &BookSide<K>,
    ) -> bool {
        book.best_price()
            .is_some_and(|best_price| Self::prices_cross(side, price, best_price))
    }

    pub fn check_self_trade(&self, agressor_user_id: Uuid, order_user_id: Uuid) -> SelfTradeAction {
        if agressor_user_id == order_user_id {
            return self.config.self_trade_action;
        }
        SelfTradeAction::Allow
    }
}

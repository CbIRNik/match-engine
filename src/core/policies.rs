use uuid::Uuid;

use crate::core::{
    storage::BookSide,
    types::{
        Amount, CancelReason, CoreConfig, OrderSide, Price, PriceKey, ProcessOrder, RejectReason,
        SelfTradeAction, TimeInForce,
    },
};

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
        match side {
            OrderSide::Buy => maker_price <= aggressor_price,
            OrderSide::Sell => maker_price >= aggressor_price,
        }
    }

    pub fn check_liquidity<K: PriceKey>(
        &self,
        order: &ProcessOrder,
        book: &BookSide<K>,
    ) -> Result<(), CancelReason> {
        if !matches!(order.tif, TimeInForce::FOK) {
            return Ok(());
        }

        let book_liquidity = match self.config.self_trade_action {
            SelfTradeAction::Allow => book.get_all_liquidity(order.price, order.amount),
            _ => book.get_non_self_liquidity(order.price, order.amount, order.user_id),
        };

        if order.amount > book_liquidity {
            return Err(CancelReason::FokLiquidityShortage);
        }
        Ok(())
    }

    pub fn check_post_only_limit<K: PriceKey>(
        &self,
        side: OrderSide,
        price: Price,
        book: &BookSide<K>,
    ) -> Result<(), RejectReason> {
        let crosses_book = match side {
            OrderSide::Buy => book.best_price().is_some_and(|p| price >= p),
            OrderSide::Sell => book.best_price().is_some_and(|p| price <= p),
        };
        if crosses_book {
            return Err(RejectReason::PostOnlyViolation);
        }
        Ok(())
    }

    pub fn check_self_trade(&self, agressor_user_id: Uuid, order_user_id: Uuid) -> SelfTradeAction {
        if agressor_user_id == order_user_id {
            return self.config.self_trade_action;
        }
        SelfTradeAction::Allow
    }
}

#[macro_use]
mod macros;

pub mod contract;
pub mod matcher;
pub mod policies;
pub mod sequential;
pub mod storage;
pub mod types;

use std::cmp::Reverse;

use smallvec::{SmallVec, smallvec};

use crate::core::{
    contract::Core,
    matcher::Matcher,
    policies::{FokPreflight, PolicyChecker},
    sequential::{OrderId, Sequential, TradeId},
    storage::BookSide,
    types::{
        Amount, BookOrder, CancelReason, CoreAmend, CoreConfig, CoreEvent, CoreOrder,
        CoreOrderType, OrderSide, Price, ProcessOrder, RejectReason, SelfTradeAction, TimeInForce,
    },
};

pub struct CoreEngine {
    pub config: CoreConfig,
    asks: BookSide<Price>,
    bids: BookSide<Reverse<Price>>,
    trade_id: TradeId,
    order_id: OrderId,
    matcher: Matcher,
    policy_checker: PolicyChecker,
}

impl Default for CoreEngine {
    fn default() -> Self {
        Self::new(CoreConfig::default())
    }
}

impl CoreEngine {
    pub fn new(config: CoreConfig) -> Self {
        let policy_checker = PolicyChecker::new(config);
        Self {
            config,
            asks: BookSide::new(),
            bids: BookSide::new(),
            trade_id: TradeId::default(),
            order_id: OrderId::default(),
            matcher: Matcher::new(policy_checker),
            policy_checker,
        }
    }

    pub fn process(&mut self, order: CoreOrder) -> SmallVec<[CoreEvent; 16]> {
        if let Err(reason) = self.policy_checker.check_amount(order.amount) {
            return smallvec![CoreEvent::OrderRejected { reason }];
        }

        match order.order_type {
            CoreOrderType::Market => {
                let order_id = self.order_id.next();
                self.execute_market(ProcessOrder {
                    order_id,
                    user_id: order.user_id,
                    side: order.side,
                    amount: order.amount,
                    price: Price::ZERO,
                    is_market: true,
                    tif: TimeInForce::GTC,
                })
            }
            CoreOrderType::Limit {
                price,
                tif,
                post_only,
            } => {
                if let Err(reason) = self.policy_checker.check_price(price) {
                    return smallvec![CoreEvent::OrderRejected { reason }];
                }
                if let Err(reason) = self.policy_checker.check_post_only_tif(post_only, tif) {
                    return smallvec![CoreEvent::OrderRejected { reason }];
                }
                if post_only && self.check_against_book(order.side, price) {
                    return smallvec![CoreEvent::OrderRejected {
                        reason: RejectReason::PostOnlyViolation
                    }];
                }
                let order_id = self.order_id.next();
                self.execute_limit(ProcessOrder {
                    order_id,
                    user_id: order.user_id,
                    side: order.side,
                    amount: order.amount,
                    price,
                    is_market: false,
                    tif,
                })
            }
        }
    }

    pub fn cancel(&mut self, order_id: OrderId, side: OrderSide) -> Option<CoreEvent> {
        let removed = match side {
            OrderSide::Buy => self.bids.remove(order_id),
            OrderSide::Sell => self.asks.remove(order_id),
        }?;

        Some(CoreEvent::OrderCancelled {
            order_id: removed.order_id,
            remaining_amount: removed.amount,
            reason: CancelReason::UserRequest,
        })
    }

    pub fn amend(
        &mut self,
        order_id: OrderId,
        side: OrderSide,
        amend: CoreAmend,
    ) -> SmallVec<[CoreEvent; 16]> {
        let Some(old) = (match side {
            OrderSide::Buy => self.bids.get(order_id).copied(),
            OrderSide::Sell => self.asks.get(order_id).copied(),
        }) else {
            return SmallVec::new();
        };

        let target_amount = match amend.new_amount {
            Some(amount) => {
                if let Err(reason) = self.policy_checker.check_amount(amount) {
                    return smallvec![CoreEvent::OrderRejected { reason }];
                }
                amount
            }
            None => old.amount,
        };

        let target_price = match amend.new_price {
            Some(price) => {
                if let Err(reason) = self.policy_checker.check_price(price) {
                    return smallvec![CoreEvent::OrderRejected { reason }];
                }
                price
            }
            None => old.price,
        };

        if target_price == old.price && target_amount <= old.amount {
            if target_amount < old.amount {
                match side {
                    OrderSide::Buy => self.bids.amend_amount(order_id, target_amount),
                    OrderSide::Sell => self.asks.amend_amount(order_id, target_amount),
                };
            }
            return smallvec![CoreEvent::OrderAmended {
                order_id,
                amount: target_amount,
                price: old.price,
                side,
            }];
        }

        if amend.post_only && self.check_against_book(side, target_price) {
            return smallvec![CoreEvent::OrderRejected {
                reason: RejectReason::PostOnlyViolation
            }];
        }

        match side {
            OrderSide::Buy => self.bids.remove(order_id),
            OrderSide::Sell => self.asks.remove(order_id),
        };

        let new_order_id = self.order_id.next();
        self.execute_limit(ProcessOrder {
            order_id: new_order_id,
            user_id: old.user_id,
            side,
            amount: target_amount,
            price: target_price,
            is_market: false,
            tif: TimeInForce::GTC,
        })
    }

    fn check_against_book(&self, side: OrderSide, price: Price) -> bool {
        match side {
            OrderSide::Buy => self
                .policy_checker
                .check_book_cross(side, price, &self.asks),
            OrderSide::Sell => self
                .policy_checker
                .check_book_cross(side, price, &self.bids),
        }
    }

    pub fn bids(&self) -> &BookSide<Reverse<Price>> {
        &self.bids
    }

    pub fn asks(&self) -> &BookSide<Price> {
        &self.asks
    }

    fn execute_market(&mut self, mut order: ProcessOrder) -> SmallVec<[CoreEvent; 16]> {
        let mut events = match order.side {
            OrderSide::Buy => {
                self.matcher
                    .hard_match(&mut order, &mut self.asks, &mut self.trade_id)
            }
            OrderSide::Sell => {
                self.matcher
                    .hard_match(&mut order, &mut self.bids, &mut self.trade_id)
            }
        };

        if order.amount.is_positive() {
            events.push(CoreEvent::OrderCancelled {
                order_id: order.order_id,
                remaining_amount: order.amount,
                reason: CancelReason::IocExpired,
            });
        }
        events
    }

    fn execute_limit(&mut self, mut order: ProcessOrder) -> SmallVec<[CoreEvent; 16]> {
        let liquidity_check = match order.side {
            OrderSide::Buy => self.policy_checker.check_liquidity(&order, &self.asks),
            OrderSide::Sell => self.policy_checker.check_liquidity(&order, &self.bids),
        };
        match liquidity_check {
            FokPreflight::Ready => {}
            FokPreflight::LiquidityShortage => {
                return smallvec![CoreEvent::OrderCancelled {
                    order_id: order.order_id,
                    remaining_amount: order.amount,
                    reason: CancelReason::FokLiquidityShortage,
                }];
            }
            FokPreflight::SelfTrade { maker_order_id } => {
                let mut events = SmallVec::new();
                if self.config.self_trade_action == SelfTradeAction::CancelBoth {
                    let maker = match order.side {
                        OrderSide::Buy => self.asks.remove(maker_order_id),
                        OrderSide::Sell => self.bids.remove(maker_order_id),
                    }
                    .expect("FOK preflight maker must remain in the book");
                    events.push(CoreEvent::MakerCancelled {
                        order_id: maker.order_id,
                        remaining_amount: maker.amount,
                        reason: CancelReason::SelfTrade,
                    });
                }
                events.push(CoreEvent::OrderCancelled {
                    order_id: order.order_id,
                    remaining_amount: order.amount,
                    reason: CancelReason::SelfTrade,
                });
                return events;
            }
        }

        let mut events = match order.side {
            OrderSide::Buy => {
                self.matcher
                    .hard_match(&mut order, &mut self.asks, &mut self.trade_id)
            }
            OrderSide::Sell => {
                self.matcher
                    .hard_match(&mut order, &mut self.bids, &mut self.trade_id)
            }
        };

        if order.amount.is_positive() {
            match order.tif {
                TimeInForce::GTC => {
                    let book_order = BookOrder {
                        user_id: order.user_id,
                        order_id: order.order_id,
                        price: order.price,
                        amount: order.amount,
                    };
                    match order.side {
                        OrderSide::Buy => self.bids.insert(book_order),
                        OrderSide::Sell => self.asks.insert(book_order),
                    }
                    events.push(CoreEvent::OrderPlaced {
                        order_id: order.order_id,
                        amount: order.amount,
                        price: order.price,
                        side: order.side,
                    });
                }
                TimeInForce::IOC => {
                    events.push(CoreEvent::OrderCancelled {
                        order_id: order.order_id,
                        remaining_amount: order.amount,
                        reason: CancelReason::IocExpired,
                    });
                }
                TimeInForce::FOK => (),
            }
        }
        events
    }
}

impl Core for CoreEngine {
    fn new(config: CoreConfig) -> Self {
        CoreEngine::new(config)
    }

    fn process(&mut self, order: CoreOrder) -> SmallVec<[CoreEvent; 16]> {
        CoreEngine::process(self, order)
    }

    fn cancel(&mut self, order_id: OrderId, side: OrderSide) -> Option<CoreEvent> {
        CoreEngine::cancel(self, order_id, side)
    }

    fn amend(
        &mut self,
        order_id: OrderId,
        side: OrderSide,
        amend: CoreAmend,
    ) -> SmallVec<[CoreEvent; 16]> {
        CoreEngine::amend(self, order_id, side, amend)
    }

    fn best_bid(&self) -> Option<Price> {
        self.bids.best_price()
    }

    fn best_ask(&self) -> Option<Price> {
        self.asks.best_price()
    }

    fn best_bid_level(&self) -> Option<(Price, Amount)> {
        self.bids.best_level()
    }

    fn best_ask_level(&self) -> Option<(Price, Amount)> {
        self.asks.best_level()
    }

    fn bid_levels(&self) -> impl Iterator<Item = (Price, Amount)> + '_ {
        self.bids.levels()
    }

    fn ask_levels(&self) -> impl Iterator<Item = (Price, Amount)> + '_ {
        self.asks.levels()
    }

    fn bid_orders(&self) -> impl Iterator<Item = &BookOrder> + '_ {
        self.bids.iter()
    }

    fn ask_orders(&self) -> impl Iterator<Item = &BookOrder> + '_ {
        self.asks.iter()
    }
}

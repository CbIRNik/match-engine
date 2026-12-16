pub mod contract;
pub mod external;
pub mod id_map;
pub mod logger;
pub mod public_data;

use smallvec::SmallVec;

use crate::{
    adapter::{
        contract::Engine,
        external::{
            AmendOrder, ClientOrderId, EngineConfig, EngineConfigError, EngineEvent, IncomingOrder,
            Trade, to_core_amend, to_core_order,
        },
        id_map::OrderIdMap,
        public_data::{Bbo, OrderBookSnapshot, PriceLevel},
    },
    core::{
        CoreEngine,
        contract::Core,
        types::{Amount, CoreConfig, CoreEvent, FixedPoint, Price, RejectReason},
    },
};

pub struct MatchEngine<C: Core = CoreEngine> {
    pub config: EngineConfig,
    tick_size: Option<Price>,
    lot_size: Option<Amount>,
    core: C,
    id_map: OrderIdMap,
}

impl Default for MatchEngine {
    fn default() -> Self {
        Self::new(EngineConfig::default())
    }
}

fn normalize_step<T: FixedPoint>(step: Option<T>, err: EngineConfigError) -> Result<Option<T>, EngineConfigError> {
    match step {
        None => Ok(None),
        Some(value) if !value.is_valid_order() => Err(err),
        Some(value) if value == T::ONE => Ok(None),
        Some(value) => Ok(Some(value)),
    }
}

impl<C: Core> MatchEngine<C> {
    pub fn new(config: EngineConfig) -> Self {
        Self::try_new(config).expect("invalid EngineConfig")
    }

    pub fn try_new(config: EngineConfig) -> Result<Self, EngineConfigError> {
        let tick_size = normalize_step(config.tick_size, EngineConfigError::InvalidTickSize)?;
        let lot_size = normalize_step(config.lot_size, EngineConfigError::InvalidLotSize)?;

        Ok(Self {
            config,
            tick_size,
            lot_size,
            core: C::new(CoreConfig::from(&config)),
            id_map: OrderIdMap::new(),
        })
    }

    pub fn process(&mut self, order: IncomingOrder) -> SmallVec<[EngineEvent; 16]> {
        let client_order_id = order.client_order_id;
        if self.id_map.contains_client(client_order_id) {
            return Self::reject_event(client_order_id, RejectReason::DuplicateClientOrderId);
        }
        let core_order = match to_core_order(&order, self.tick_size, self.lot_size) {
            Ok(core_order) => core_order,
            Err(reason) => return Self::reject_event(client_order_id, reason),
        };
        let core_events = self.core.process(core_order);
        self.map_core_events(client_order_id, core_events)
    }

    pub fn amend_order(&mut self, amend: AmendOrder) -> SmallVec<[EngineEvent; 16]> {
        let client_order_id = amend.client_order_id;
        let Some((old_order_id, side)) = self.id_map.get_by_client(client_order_id) else {
            return SmallVec::new();
        };

        let core_amend = match to_core_amend(&amend, self.tick_size, self.lot_size) {
            Ok(core_amend) => core_amend,
            Err(reason) => return Self::reject_event(client_order_id, reason),
        };

        let core_events = self.core.amend(old_order_id, side, core_amend);
        let replaced = !matches!(
            core_events.as_slice(),
            [CoreEvent::OrderRejected { .. }] | [CoreEvent::OrderAmended { .. }]
        ) && !core_events.is_empty();
        if replaced {
            self.id_map.remove(old_order_id);
        }

        self.map_core_events(client_order_id, core_events)
    }

    fn reject_event(
        order_id: ClientOrderId,
        reason: RejectReason,
    ) -> SmallVec<[EngineEvent; 16]> {
        let mut events = SmallVec::new();
        events.push(EngineEvent::OrderRejected { order_id, reason });
        events
    }

    fn map_core_events(
        &mut self,
        client_order_id: ClientOrderId,
        core_events: SmallVec<[CoreEvent; 16]>,
    ) -> SmallVec<[EngineEvent; 16]> {
        let mut events = SmallVec::with_capacity(core_events.len());
        for event in core_events {
            match event {
                CoreEvent::OrderPlaced {
                    order_id,
                    amount,
                    price,
                    side,
                } => {
                    self.id_map.insert(order_id, client_order_id, side);
                    events.push(EngineEvent::OrderPlaced {
                        order_id: client_order_id,
                        amount,
                        price,
                        side,
                    });
                }
                CoreEvent::OrderAmended {
                    order_id: _,
                    amount,
                    price,
                    side,
                } => {
                    events.push(EngineEvent::OrderAmended {
                        order_id: client_order_id,
                        amount,
                        price,
                        side,
                    });
                }
                CoreEvent::TradeExecuted(trade) => {
                    let maker_order_id = self
                        .id_map
                        .get(trade.maker_order_id)
                        .expect("resting maker order_id must exist in OrderIdMap");
                    events.push(EngineEvent::TradeExecuted(Trade {
                        amount: trade.amount,
                        buyer_id: trade.buyer_id,
                        price: trade.price,
                        seller_id: trade.seller_id,
                        trade_id: trade.trade_id,
                        maker_order_id,
                        taker_order_id: client_order_id,
                    }));
                }
                CoreEvent::MakerFilled { order_id } => {
                    self.id_map.remove(order_id);
                }
                CoreEvent::MakerCancelled {
                    order_id,
                    remaining_amount,
                    reason,
                } => {
                    let maker_client_order_id = self
                        .id_map
                        .remove(order_id)
                        .expect("cancelled maker order_id must exist in OrderIdMap");
                    events.push(EngineEvent::OrderCancelled {
                        order_id: maker_client_order_id,
                        remaining_amount,
                        reason,
                    });
                }
                CoreEvent::OrderCancelled {
                    remaining_amount,
                    reason,
                    ..
                } => {
                    events.push(EngineEvent::OrderCancelled {
                        order_id: client_order_id,
                        remaining_amount,
                        reason,
                    });
                }
                CoreEvent::OrderRejected { reason } => {
                    events.push(EngineEvent::OrderRejected {
                        order_id: client_order_id,
                        reason,
                    });
                }
            }
        }
        events
    }

    pub fn cancel_order(&mut self, client_order_id: ClientOrderId) -> Option<EngineEvent> {
        let (order_id, side) = self.id_map.get_by_client(client_order_id)?;
        let CoreEvent::OrderCancelled {
            order_id,
            remaining_amount,
            reason,
        } = self.core.cancel(order_id, side)?
        else {
            return None;
        };

        self.id_map.remove(order_id);
        Some(EngineEvent::OrderCancelled {
            order_id: client_order_id,
            remaining_amount,
            reason,
        })
    }

    pub fn best_bid(&self) -> Option<Price> {
        self.core.best_bid()
    }

    pub fn best_ask(&self) -> Option<Price> {
        self.core.best_ask()
    }

    pub fn bbo(&self) -> Bbo {
        Bbo {
            bid: self.core.best_bid_level().map(Self::to_price_level),
            ask: self.core.best_ask_level().map(Self::to_price_level),
        }
    }

    pub fn depth(&self, limit: usize) -> OrderBookSnapshot {
        OrderBookSnapshot {
            bids: self
                .core
                .bid_levels()
                .take(limit)
                .map(Self::to_price_level)
                .collect(),
            asks: self
                .core
                .ask_levels()
                .take(limit)
                .map(Self::to_price_level)
                .collect(),
        }
    }

    fn to_price_level((price, amount): (Price, Amount)) -> PriceLevel {
        PriceLevel { price, amount }
    }

    pub(crate) fn core(&self) -> &C {
        &self.core
    }

    pub(crate) fn id_map(&self) -> &OrderIdMap {
        &self.id_map
    }
}

impl<C: Core> Engine for MatchEngine<C> {
    fn process(&mut self, order: IncomingOrder) -> SmallVec<[EngineEvent; 16]> {
        MatchEngine::process(self, order)
    }

    fn cancel_order(&mut self, client_order_id: ClientOrderId) -> Option<EngineEvent> {
        MatchEngine::cancel_order(self, client_order_id)
    }

    fn amend_order(&mut self, amend: AmendOrder) -> SmallVec<[EngineEvent; 16]> {
        MatchEngine::amend_order(self, amend)
    }

    fn best_bid(&self) -> Option<Price> {
        MatchEngine::best_bid(self)
    }

    fn best_ask(&self) -> Option<Price> {
        MatchEngine::best_ask(self)
    }

    fn bbo(&self) -> Bbo {
        MatchEngine::bbo(self)
    }

    fn depth(&self, limit: usize) -> OrderBookSnapshot {
        MatchEngine::depth(self, limit)
    }
}

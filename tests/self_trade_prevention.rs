use match_engine::{
    AmendOrder, Amount, CancelReason, ClientOrderId, EngineConfig, EngineEvent, IncomingOrder,
    MatchEngine, OrderSide, OrderType, Price, SelfTradeAction, TimeInForce,
};
use uuid::Uuid;

fn cid(id: u128) -> ClientOrderId {
    Uuid::from_u128(0x7000_0000 + id)
}

fn user(id: u128) -> Uuid {
    Uuid::from_u128(0x8000_0000 + id)
}

fn limit(
    id: u128,
    uid: u128,
    side: OrderSide,
    amount: u128,
    p: u128,
    tif: TimeInForce,
) -> IncomingOrder {
    IncomingOrder {
        client_order_id: cid(id),
        user_id: user(uid),
        side,
        amount: Amount(amount),
        order_type: OrderType::Limit {
            post_only: false,
            price: Price(p),
            tif,
        },
    }
}

fn market(id: u128, uid: u128, side: OrderSide, amount: u128) -> IncomingOrder {
    IncomingOrder {
        client_order_id: cid(id),
        user_id: user(uid),
        side,
        amount: Amount(amount),
        order_type: OrderType::Market,
    }
}

fn engine(action: SelfTradeAction) -> MatchEngine {
    MatchEngine::new(EngineConfig {
        self_trade_action: action,
        ..EngineConfig::default()
    })
}

#[test]
fn default_policy_cancels_taker_and_keeps_maker() {
    let mut engine = MatchEngine::default();
    engine.process(limit(1, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));

    let events = engine.process(limit(2, 1, OrderSide::Buy, 5, 10_000, TimeInForce::GTC));
    assert!(matches!(
        events.as_slice(),
        [EngineEvent::OrderCancelled {
            order_id,
            remaining_amount: Amount(5),
            reason: CancelReason::SelfTrade,
        }] if *order_id == cid(2)
    ));
    assert!(engine.cancel_order(cid(1)).is_some());
    assert_uncrossed(&engine);
}

fn assert_uncrossed(engine: &MatchEngine) {
    if let (Some(bid), Some(ask)) = (engine.best_bid(), engine.best_ask()) {
        assert!(bid < ask, "crossed book: bid={bid:?}, ask={ask:?}");
    }
}

#[test]
fn cancel_maker_removes_self_order_then_matches_and_releases_client_id() {
    let mut engine = engine(SelfTradeAction::CancelMaker);
    engine.process(limit(1, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 2, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));

    let events = engine.process(limit(3, 1, OrderSide::Buy, 8, 10_000, TimeInForce::GTC));
    assert!(matches!(
        &events[..],
        [
            EngineEvent::OrderCancelled {
                order_id,
                remaining_amount: Amount(5),
                reason: CancelReason::SelfTrade,
            },
            EngineEvent::TradeExecuted(trade),
            EngineEvent::OrderPlaced {
                order_id: placed_id,
                amount: Amount(3),
                price: Price(10_000),
                side: OrderSide::Buy,
            }
        ] if *order_id == cid(1)
            && trade.maker_order_id == cid(2)
            && trade.amount == Amount(5)
            && *placed_id == cid(3)
    ));
    assert!(engine.cancel_order(cid(1)).is_none());
    assert_uncrossed(&engine);

    // CancelMaker removes the maker mapping, so the client ID can be reused.
    let reused = engine.process(limit(1, 1, OrderSide::Sell, 2, 10_100, TimeInForce::GTC));
    assert!(
        matches!(reused.as_slice(), [EngineEvent::OrderPlaced { order_id, .. }] if *order_id == cid(1))
    );
    assert_eq!(
        engine.cancel_order(cid(1)).map(|event| match event {
            EngineEvent::OrderCancelled {
                remaining_amount, ..
            } => remaining_amount,
            other => panic!("expected cancellation, got {other:?}"),
        }),
        Some(Amount(2))
    );
}

#[test]
fn cancel_maker_fok_preflight_preserves_book_on_shortage_and_cancels_self_orders_on_fill() {
    let mut engine = engine(SelfTradeAction::CancelMaker);
    engine.process(limit(1, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 2, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(3, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(4, 3, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));

    let miss = engine.process(limit(5, 1, OrderSide::Buy, 11, 10_000, TimeInForce::FOK));
    assert!(matches!(
        miss.as_slice(),
        [EngineEvent::OrderCancelled {
            order_id,
            remaining_amount: Amount(11),
            reason: CancelReason::FokLiquidityShortage,
        }] if *order_id == cid(5)
    ));

    let fill = engine.process(limit(6, 1, OrderSide::Buy, 10, 10_000, TimeInForce::FOK));
    assert!(matches!(
        &fill[..],
        [
            EngineEvent::OrderCancelled { order_id: cid1, reason: CancelReason::SelfTrade, .. },
            EngineEvent::TradeExecuted(trade1),
            EngineEvent::OrderCancelled { order_id: cid3, reason: CancelReason::SelfTrade, .. },
            EngineEvent::TradeExecuted(trade2),
        ] if *cid1 == cid(1)
            && trade1.maker_order_id == cid(2)
            && trade1.amount == Amount(5)
            && *cid3 == cid(3)
            && trade2.maker_order_id == cid(4)
            && trade2.amount == Amount(5)
    ));
    assert!(engine.cancel_order(cid(1)).is_none());
    assert!(engine.cancel_order(cid(3)).is_none());
    assert_uncrossed(&engine);
}

#[test]
fn allow_permits_self_trade_and_counts_own_liquidity_in_fok() {
    let mut engine = engine(SelfTradeAction::Allow);
    engine.process(limit(1, 1, OrderSide::Sell, 10, 10_000, TimeInForce::GTC));
    let events = engine.process(limit(2, 1, OrderSide::Buy, 10, 10_000, TimeInForce::FOK));
    assert!(matches!(
        events.as_slice(),
        [EngineEvent::TradeExecuted(trade)]
            if trade.maker_order_id == cid(1)
                && trade.buyer_id == user(1)
                && trade.seller_id == user(1)
                && trade.amount == Amount(10)
    ));
    assert_uncrossed(&engine);
}

#[test]
fn cancel_taker_keeps_maker_and_cancels_unfilled_taker_remainder() {
    let mut engine = engine(SelfTradeAction::CancelTaker);
    engine.process(limit(1, 2, OrderSide::Sell, 3, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(3, 3, OrderSide::Sell, 4, 10_000, TimeInForce::GTC));

    let events = engine.process(limit(4, 1, OrderSide::Buy, 10, 10_000, TimeInForce::IOC));
    assert!(matches!(
        &events[..],
        [
            EngineEvent::TradeExecuted(trade),
            EngineEvent::OrderCancelled {
                order_id,
                remaining_amount: Amount(7),
                reason: CancelReason::SelfTrade,
            }
        ] if trade.maker_order_id == cid(1)
            && trade.amount == Amount(3)
            && *order_id == cid(4)
    ));
    assert_eq!(
        engine.cancel_order(cid(2)).map(|event| match event {
            EngineEvent::OrderCancelled {
                remaining_amount, ..
            } => remaining_amount,
            other => panic!("expected cancellation, got {other:?}"),
        }),
        Some(Amount(5))
    );
    assert!(engine.cancel_order(cid(4)).is_none());
    assert_uncrossed(&engine);
}

#[test]
fn cancel_both_cancels_first_self_maker_and_taker_after_prior_fills() {
    let mut engine = engine(SelfTradeAction::CancelBoth);
    engine.process(limit(1, 2, OrderSide::Sell, 2, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));

    let events = engine.process(limit(3, 1, OrderSide::Buy, 10, 10_000, TimeInForce::GTC));
    assert!(matches!(
        &events[..],
        [
            EngineEvent::TradeExecuted(trade),
            EngineEvent::OrderCancelled {
                order_id: maker_id,
                remaining_amount: Amount(5),
                reason: CancelReason::SelfTrade,
            },
            EngineEvent::OrderCancelled {
                order_id: taker_id,
                remaining_amount: Amount(8),
                reason: CancelReason::SelfTrade,
            }
        ] if trade.maker_order_id == cid(1)
            && trade.amount == Amount(2)
            && *maker_id == cid(2)
            && *taker_id == cid(3)
    ));
    assert!(engine.cancel_order(cid(2)).is_none());
    assert!(engine.cancel_order(cid(3)).is_none());
    assert_uncrossed(&engine);
}

#[test]
fn fok_cancel_taker_checks_fifo_before_mutating_and_stops_at_filled_amount() {
    let mut engine = engine(SelfTradeAction::CancelTaker);
    engine.process(limit(1, 2, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(3, 3, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));

    let blocked = engine.process(limit(4, 1, OrderSide::Buy, 8, 10_000, TimeInForce::FOK));
    assert!(matches!(
        blocked.as_slice(),
        [EngineEvent::OrderCancelled {
            order_id,
            remaining_amount: Amount(8),
            reason: CancelReason::SelfTrade,
        }] if *order_id == cid(4)
    ));

    // Filling from the first maker satisfies FOK before the own maker is reached.
    let filled = engine.process(limit(5, 1, OrderSide::Buy, 5, 10_000, TimeInForce::FOK));
    assert!(matches!(
        filled.as_slice(),
        [EngineEvent::TradeExecuted(trade)]
            if trade.maker_order_id == cid(1) && trade.amount == Amount(5)
    ));
    assert!(engine.cancel_order(cid(2)).is_some());
    assert!(engine.cancel_order(cid(3)).is_some());
    assert_uncrossed(&engine);
}

#[test]
fn fok_cancel_both_cancels_self_maker_without_partial_trades() {
    let mut engine = engine(SelfTradeAction::CancelBoth);
    engine.process(limit(1, 2, OrderSide::Sell, 3, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(3, 3, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));

    let events = engine.process(limit(4, 1, OrderSide::Buy, 7, 10_000, TimeInForce::FOK));
    assert!(matches!(
        &events[..],
        [
            EngineEvent::OrderCancelled {
                order_id: maker_id,
                remaining_amount: Amount(5),
                reason: CancelReason::SelfTrade,
            },
            EngineEvent::OrderCancelled {
                order_id: taker_id,
                remaining_amount: Amount(7),
                reason: CancelReason::SelfTrade,
            }
        ] if *maker_id == cid(2) && *taker_id == cid(4)
    ));
    assert!(engine.cancel_order(cid(2)).is_none());
    assert!(engine.cancel_order(cid(1)).is_some());
    assert!(engine.cancel_order(cid(3)).is_some());
    assert_uncrossed(&engine);
}

#[test]
fn market_order_uses_cancel_maker_and_continues_matching() {
    let mut engine = engine(SelfTradeAction::CancelMaker);
    engine.process(limit(1, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 2, OrderSide::Sell, 5, 10_020, TimeInForce::GTC));

    let events = engine.process(market(3, 1, OrderSide::Buy, 5));
    assert!(matches!(
        &events[..],
        [
            EngineEvent::OrderCancelled {
                order_id: maker_id,
                reason: CancelReason::SelfTrade,
                ..
            },
            EngineEvent::TradeExecuted(trade),
        ] if *maker_id == cid(1)
            && trade.maker_order_id == cid(2)
            && trade.amount == Amount(5)
    ));
    assert_uncrossed(&engine);
}

#[test]
fn amend_replacement_runs_stp_and_removes_old_mapping() {
    let mut engine = engine(SelfTradeAction::CancelTaker);
    engine.process(limit(1, 1, OrderSide::Sell, 5, 10_000, TimeInForce::GTC));
    engine.process(limit(2, 1, OrderSide::Buy, 2, 9_000, TimeInForce::GTC));

    let events = engine.amend_order(AmendOrder {
        client_order_id: cid(2),
        new_amount: None,
        new_price: Some(Price(10_000)),
        post_only: false,
    });
    assert!(matches!(
        events.as_slice(),
        [EngineEvent::OrderCancelled {
            order_id,
            remaining_amount: Amount(2),
            reason: CancelReason::SelfTrade,
        }] if *order_id == cid(2)
    ));
    assert!(engine.cancel_order(cid(2)).is_none());
    assert!(engine.cancel_order(cid(1)).is_some());
    assert_uncrossed(&engine);
}

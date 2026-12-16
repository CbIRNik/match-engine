use match_engine::{
    AmendOrder, Amount, CancelReason, ClientOrderId, EngineConfig, EngineConfigError, EngineEvent,
    IncomingOrder, MatchEngine, OrderSide, OrderType, Price, RejectReason, SelfTradeAction,
    TimeInForce,
};
use uuid::Uuid;

fn cid(id: u128) -> ClientOrderId {
    Uuid::from_u128(0x1000_0000 + id)
}

fn user(id: u128) -> Uuid {
    Uuid::from_u128(0x2000_0000 + id)
}

fn price(ticks: u128) -> Price {
    Price(ticks)
}

fn limit(
    id: u128,
    uid: u128,
    side: OrderSide,
    amount: u128,
    p: u128,
    tif: TimeInForce,
    post_only: bool,
) -> IncomingOrder {
    IncomingOrder {
        client_order_id: cid(id),
        user_id: user(uid),
        side,
        amount: Amount(amount),
        order_type: OrderType::Limit {
            post_only,
            price: price(p),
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

#[test]
fn rejects_zero_and_over_max_amounts() {
    let mut engine = MatchEngine::default();

    for (idx, order) in [
        limit(1, 1, OrderSide::Buy, 0, 10_000, TimeInForce::GTC, false),
        limit(2, 1, OrderSide::Sell, 0, 10_000, TimeInForce::GTC, false),
        market(3, 1, OrderSide::Buy, 0),
        market(4, 1, OrderSide::Sell, 0),
        limit(
            5,
            1,
            OrderSide::Buy,
            u128::from(u64::MAX) + 1,
            10_000,
            TimeInForce::GTC,
            false,
        ),
        market(6, 1, OrderSide::Sell, u128::MAX),
    ]
    .into_iter()
    .enumerate()
    {
        let expected_cid = cid((idx + 1) as u128);
        let events = engine.process(order);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            EngineEvent::OrderRejected {
                order_id,
                reason: RejectReason::InvalidAmount
            } if order_id == expected_cid
        ));
    }
}

#[test]
fn accepts_boundary_max_u64_and_min_positive_amounts_and_prices() {
    let mut engine = MatchEngine::default();

    let ev_min = engine.process(limit(
        1,
        1,
        OrderSide::Sell,
        1,
        1,
        TimeInForce::GTC,
        false,
    ));
    assert!(matches!(
        ev_min.as_slice(),
        [EngineEvent::OrderPlaced { amount, price: p, .. }]
            if *amount == Amount(1) && *p == Price(1)
    ));

    let ev_max = engine.process(limit(
        2,
        2,
        OrderSide::Sell,
        Amount::MAX_ORDER.raw(),
        Price::MAX_ORDER.raw(),
        TimeInForce::GTC,
        false,
    ));
    assert!(matches!(
        ev_max.as_slice(),
        [EngineEvent::OrderPlaced { amount, price: p, .. }]
            if *amount == Amount::MAX_ORDER && *p == Price::MAX_ORDER
    ));
}

#[test]
fn rejects_order_when_both_amount_and_price_are_invalid() {
    let mut engine = MatchEngine::default();
    let ev = engine.process(limit(
        1,
        1,
        OrderSide::Buy,
        0,
        0,
        TimeInForce::GTC,
        false,
    ));
    assert!(matches!(
        ev.as_slice(),
        [EngineEvent::OrderRejected {
            reason: RejectReason::InvalidPrice | RejectReason::InvalidAmount,
            ..
        }]
    ));
}

#[test]
fn rejects_zero_and_over_max_prices() {
    let mut engine = MatchEngine::default();

    for (idx, p) in [0u128, u128::from(u64::MAX) + 1, u128::MAX]
        .into_iter()
        .enumerate()
    {
        let ev = engine.process(limit(
            (idx + 1) as u128,
            1,
            OrderSide::Buy,
            10,
            p,
            TimeInForce::GTC,
            false,
        ));
        assert!(
            matches!(
                ev.as_slice(),
                [EngineEvent::OrderRejected {
                    reason: RejectReason::InvalidPrice,
                    ..
                }]
            ),
            "expected InvalidPrice for {p}, got {ev:?}"
        );
    }
}

#[test]
fn post_only_rules_on_both_sides_and_non_gtc_tifs() {
    let mut engine: MatchEngine = MatchEngine::new(EngineConfig {
        self_trade_action: SelfTradeAction::Allow,
        ..EngineConfig::default()
    });

    // PostOnly on Market (both sides) and IOC/FOK Limit -> PostOnlyViolation.
    for (idx, order) in [
        IncomingOrder {
            client_order_id: cid(1),
            user_id: user(1),
            side: OrderSide::Buy,
            amount: Amount(10),
            order_type: OrderType::Limit {
                post_only: true,
                price: price(10_000),
                tif: TimeInForce::IOC,
            },
        },
        IncomingOrder {
            client_order_id: cid(2),
            user_id: user(1),
            side: OrderSide::Sell,
            amount: Amount(10),
            order_type: OrderType::Limit {
                post_only: true,
                price: price(10_000),
                tif: TimeInForce::FOK,
            },
        },
    ]
    .into_iter()
    .enumerate()
    {
        let ev = engine.process(order);
        assert!(
            matches!(
                ev.as_slice(),
                [EngineEvent::OrderRejected {
                    reason: RejectReason::PostOnlyViolation,
                    ..
                }]
            ),
            "case {idx} failed: {ev:?}"
        );
    }

    // Seed BBO: best bid 99.50, best ask 100.50
    engine.process(limit(10, 1, OrderSide::Buy, 10, 9_950, TimeInForce::GTC, true));
    engine.process(limit(11, 2, OrderSide::Sell, 10, 10_050, TimeInForce::GTC, true));

    // Crossing or equal to BBO must be rejected for PostOnly.
    for (id, side, p) in [
        (12, OrderSide::Buy, 10_050),
        (13, OrderSide::Buy, 10_060),
        (14, OrderSide::Sell, 9_950),
        (15, OrderSide::Sell, 9_940),
    ] {
        let ev = engine.process(limit(id, 3, side, 5, p, TimeInForce::GTC, true));
        assert!(matches!(
            ev.as_slice(),
            [EngineEvent::OrderRejected {
                reason: RejectReason::PostOnlyViolation,
                ..
            }]
        ));
    }

    // Strictly inside spread must succeed.
    let ev_bid = engine.process(limit(16, 3, OrderSide::Buy, 5, 10_049, TimeInForce::GTC, true));
    let ev_ask = engine.process(limit(17, 3, OrderSide::Sell, 5, 10_050, TimeInForce::GTC, true));
    assert!(matches!(ev_bid.as_slice(), [EngineEvent::OrderPlaced { .. }]));
    assert!(matches!(ev_ask.as_slice(), [EngineEvent::OrderPlaced { .. }]));

    // Ensure non-post-only IOC on empty side still cancels rather than rejects.
    let ev_ioc = engine.process(limit(18, 3, OrderSide::Buy, 5, 9_000, TimeInForce::IOC, false));
    assert!(matches!(
        ev_ioc.as_slice(),
        [EngineEvent::OrderCancelled {
            reason: CancelReason::IocExpired,
            ..
        }]
    ));
}

#[test]
fn tick_size_and_lot_size_validation_and_matching() {
    let mut engine: MatchEngine = MatchEngine::new(
        EngineConfig::default()
            .with_tick_size(price(25))
            .with_lot_size(Amount(5)),
    );

    // Not multiple of tick_size=25 -> InvalidTickSize
    let bad_tick = engine.process(limit(1, 1, OrderSide::Sell, 10, 10_010, TimeInForce::GTC, false));
    assert!(matches!(
        bad_tick.as_slice(),
        [EngineEvent::OrderRejected {
            reason: RejectReason::InvalidTickSize,
            ..
        }]
    ));

    // Not multiple of lot_size=5 -> InvalidLotSize
    let bad_lot = engine.process(limit(2, 1, OrderSide::Sell, 7, 10_025, TimeInForce::GTC, false));
    assert!(matches!(
        bad_lot.as_slice(),
        [EngineEvent::OrderRejected {
            reason: RejectReason::InvalidLotSize,
            ..
        }]
    ));

    // Zero or over MAX_ORDER must still return InvalidPrice / InvalidAmount (not step error)
    for (id, amt, p, expected) in [
        (20, 10, 0, RejectReason::InvalidPrice),
        (21, 10, u128::from(u64::MAX) + 1, RejectReason::InvalidPrice),
        (22, 0, 10_025, RejectReason::InvalidAmount),
        (23, u128::from(u64::MAX) + 1, 10_025, RejectReason::InvalidAmount),
    ] {
        let ev = engine.process(limit(id, 1, OrderSide::Sell, amt, p, TimeInForce::GTC, false));
        assert!(
            matches!(
                ev.as_slice(),
                [EngineEvent::OrderRejected { reason, .. }] if *reason == expected
            ),
            "expected {expected:?} for amt={amt}, p={p}, got {ev:?}"
        );
    }

    // Valid tick_size and lot_size multiple places and matches accurately
    let placed = engine.process(limit(3, 1, OrderSide::Sell, 15, 10_025, TimeInForce::GTC, false));
    assert!(matches!(
        placed.as_slice(),
        [EngineEvent::OrderPlaced { price: p, .. }] if *p == price(10_025)
    ));

    // Amend checks both lot_size and tick_size
    let bad_amend_lot = engine.amend_order(AmendOrder {
        client_order_id: cid(3),
        new_amount: Some(Amount(6)),
        new_price: None,
        post_only: false,
    });
    assert!(matches!(
        bad_amend_lot.as_slice(),
        [EngineEvent::OrderRejected {
            reason: RejectReason::InvalidLotSize,
            ..
        }]
    ));

    let matched = engine.process(limit(4, 2, OrderSide::Buy, 5, 10_050, TimeInForce::GTC, false));
    assert!(matches!(
        matched.as_slice(),
        [EngineEvent::TradeExecuted(t)] if t.price == price(10_025) && t.amount == Amount(5)
    ));

    // Market order bypasses tick_size, still enforces lot_size
    let bad_mkt_lot = engine.process(market(5, 2, OrderSide::Buy, 3));
    assert!(matches!(
        bad_mkt_lot.as_slice(),
        [EngineEvent::OrderRejected {
            reason: RejectReason::InvalidLotSize,
            ..
        }]
    ));

    let mkt = engine.process(market(6, 2, OrderSide::Buy, 10));
    assert!(matches!(
        mkt.as_slice(),
        [EngineEvent::TradeExecuted(t)] if t.price == price(10_025) && t.amount == Amount(10)
    ));
}

#[test]
fn rejects_invalid_engine_configs() {
    for bad in [0u128, u128::from(u64::MAX) + 1, u128::MAX] {
        let bad_tick: Result<MatchEngine, _> =
            MatchEngine::try_new(EngineConfig::default().with_tick_size(Price(bad)));
        assert!(
            matches!(bad_tick, Err(EngineConfigError::InvalidTickSize)),
            "expected InvalidTickSize for {bad}"
        );

        let bad_lot: Result<MatchEngine, _> =
            MatchEngine::try_new(EngineConfig::default().with_lot_size(Amount(bad)));
        assert!(
            matches!(bad_lot, Err(EngineConfigError::InvalidLotSize)),
            "expected InvalidLotSize for {bad}"
        );
    }
}

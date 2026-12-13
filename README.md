# `match-engine`

Высокопроизводительный детерминированный движок сведения ордеров (matching engine) на Rust с разделением внешнего **Адаптера** (`MatchEngine`) и сменного **Ядра** (`CoreEngine` / `impl Core`).

---

## Возможности

- **Price-Time Priority (FIFO)**: строгий порядок исполнения по лучшей цене и времени поступления ордера.
- **Типы ордеров и TIF**:
  - `OrderType::Market`
  - `OrderType::Limit { post_only, price, tif }` с `TimeInForce::{GTC, IOC, FOK}`
- **Модификация ордера (`amend_order`)**:
  - уменьшение объёма по той же цене выполняется **на месте с сохранением FIFO-приоритета**;
  - увеличение объёма или изменение цены перевыставляет ордер (сброс приоритета, возможное пересечение спреда и матчинг);
  - при ошибке валидации или `PostOnlyViolation` исходный ордер остаётся в стакане нетронутым.
- **Отмена (`cancel_order`)** и защита от дубликата активного `ClientOrderId` (`RejectReason::DuplicateClientOrderId`).
- **Self-Trade Prevention**: `SelfTradeAction::Skip` и `SelfTradeAction::Allow` *(варианты `CancelBoth`/`CancelMaker`/`CancelTaker` объявлены в типе и запланированы к реализации)*.
- **Конфигурация инструмента**: настраиваемые `price_scale` (до `MAX_PRICE_SCALE = 18`, по умолчанию `8`) и шаг цены `tick_size`.
- **Публичные маркет-данные**: `best_bid()`, `best_ask()`, `bbo()`, `depth(limit)` (`OrderBookSnapshot`), `PublicTrade`.
- **Логирование и diff**: `Logger`, `LogDiff`, `TestReport`.

---

## Архитектура и распределение проверок

```text
Внешний мир (Decimal, Uuid / ClientOrderId, tick_size)
   │
   ▼
Adapter: MatchEngine<C: Core = CoreEngine>
   │  • OrderIdMap (ClientOrderId <-> OrderId) и защита от активных дубликатов
   │  • Конвертация Decimal -> CorePrice(u128), проверка price_scale и tick_size
   │  • Маппинг CoreEvent -> EngineEvent
   ▼
Core: CoreEngine (реализует Core)
      • Целостность стакана: check_amount (> 0, <= u64::MAX), check_price (> 0)
      • Политики книги: post_only (только GTC + без пересечения спреда), FOK-ликвидность, STP
      • Исполнение, BookSide (BTreeMap + LiquidityIndex + OrderIndex), amend, cancel
```

Адаптер отвечает за формат и внешний маппинг, а ядро — за все инварианты стакана и правила матчинга. При подмене реализации ядра через `MatchEngine::<MyCore>::new(...)` внешний контракт адаптера сохраняется.

---

## Подключение по Git (`Cargo.toml`)

```toml
[dependencies]
match-engine = { git = "https://github.com/CbIRNik/match-engine.git" }
rust_decimal = "1.43.0"
uuid = { version = "1.29.3", features = ["v4"] }
```

---

## Типы и единицы измерения

- **`Price(Decimal)`**: цена инструмента. Должна быть `> 0`, с количеством знаков после запятой не больше `price_scale` и кратна `tick_size` (если он задан в `EngineConfig`).
- **`Amount(u128)`**: объём ордера в целочисленных минимальных единицах (fixed-point, масштаб задаётся внешней системой/биржей). Допустимый диапазон на один ордер: `1..=u64::MAX` (`Amount::MAX_ORDER`); тип `u128` используется для суммирования ликвидности без переполнения.
- **`ClientOrderId` (`Uuid`)**: внешний идентификатор ордера. Активный ордер в книге уникален по `ClientOrderId` (после полного исполнения или отмены ID освобождается).

---

## Быстрый пример

```rust
use match_engine::{
    AmendOrder, Amount, Engine, EngineConfig, IncomingOrder, MatchEngine, OrderSide, OrderType,
    Price, SelfTradeAction, TimeInForce,
};
use rust_decimal::Decimal;
use uuid::Uuid;

fn main() {
    let mut engine: MatchEngine = MatchEngine::new(EngineConfig {
        self_trade_action: SelfTradeAction::Skip,
        price_scale: 2,
        tick_size: Some(Price(Decimal::new(50, 2))), // шаг 0.50
    });

    let ask_id = Uuid::new_v4();
    let maker_id = Uuid::new_v4();
    let taker_id = Uuid::new_v4();

    // Выставляем лимитную заявку на продажу 10 единиц по 100.50
    let ev1 = engine.process(IncomingOrder {
        client_order_id: ask_id,
        user_id: maker_id,
        side: OrderSide::Sell,
        amount: Amount(10),
        order_type: OrderType::Limit {
            post_only: true,
            price: Price(Decimal::new(10050, 2)),
            tif: TimeInForce::GTC,
        },
    });
    println!("placed: {ev1:?}");

    // Уменьшаем объём до 6 с сохранением места в FIFO-очереди
    let ev2 = engine.amend_order(AmendOrder {
        client_order_id: ask_id,
        new_amount: Some(Amount(6)),
        new_price: None,
        post_only: true,
    });
    println!("amended: {ev2:?}");

    // Читаем BBO и глубину стакана
    println!("bbo={:?}, depth={:?}", engine.bbo(), engine.depth(5));

    // Исполняем рыночной покупкой
    let ev3 = engine.process(IncomingOrder {
        client_order_id: Uuid::new_v4(),
        user_id: taker_id,
        side: OrderSide::Buy,
        amount: Amount(4),
        order_type: OrderType::Market,
    });
    println!("matched: {ev3:?}");

    // Отменяем остаток
    let ev4 = engine.cancel_order(ask_id);
    println!("cancelled: {ev4:?}");
}
```

---

## Публичный API `Engine` / `MatchEngine`

| Метод | Назначение |
| --- | --- |
| `MatchEngine::try_new(config)` / `new(config)` | Создание движка с проверкой `price_scale` и `tick_size` |
| `process(order: IncomingOrder) -> SmallVec<[EngineEvent; 16]>` | Обработка `Market` / `Limit` ордера |
| `amend_order(amend: AmendOrder) -> SmallVec<[EngineEvent; 16]>` | Изменение объёма и/или цены активного ордера (`OrderAmended`, либо `OrderPlaced`/`TradeExecuted` при сбросе приоритета, либо `OrderRejected` без изменения стакана) |
| `cancel_order(client_order_id) -> Option<EngineEvent>` | Отмена активного ордера (`None`, если не найден) |
| `best_bid()` / `best_ask()` / `bbo()` | Лучшие цены и объёмы бида/аска |
| `depth(limit)` | Агрегированный L2-снимок `OrderBookSnapshot { bids, asks }` |

---

## Тесты и бенчмарки

```bash
cargo test
cargo bench --bench match_engine
```

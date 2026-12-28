# A matching engine for one market

You write the core of an exchange: it keeps the order book and matches buyers with sellers. The answers are compared with an exact model, so every detail below counts.

## How your program is driven

Your program is one long-running process. It reads requests from stdin, one per line, and answers each request with exactly one line on stdout, flushed. Tokens are separated by single spaces. It exits when stdin closes.

- It must be deterministic. No clock, randomness, files, network, threads or environment variables.
- It must never crash, hang or print anything else on stdout.
- Input is always well formed.

## Requests

You answer every request with a list of events in the order they happen, joined by `;` without spaces around it, or with `-` for no event.

- `new <id> <owner> <side> <price> <qty> <kind> <peak>`. `side` is `buy` or `sell`. `kind` is `gtc`, `ioc`, `fok` or `post`. `peak` is `0` for a normal order.
- `cancel <id> <owner>`
- `amend <id> <owner> <price> <qty>`
- `depth <side> <n>`

Ids and owners are 1 to 8 letters or digits. Prices and quantities are 1 to 10^12. `peak` is from 0 to 10^12, and it's above 0 only for `gtc` and `post`.

## Events

| Event | Meaning |
|---|---|
| `trade <resting id> <incoming id> <price> <qty>` | Two orders match, at the price of the resting order |
| `rest <id> <qty>` | What is left of the incoming order, its full quantity, joins the book |
| `cancelled <id> <qty>` | An order left the book with this full quantity unfilled |
| `killed <id> <qty>` | This much of an incoming order was not filled and is dropped |
| `reject <id> <reason>` | Nothing happened |
| `level <price> <qty>` | One line of `depth` |

## Matching

1. An incoming order matches resting orders on the other side while it has quantity left and prices cross: a buy crosses sells at its price or lower, a sell crosses buys at its price or higher.
2. The best price goes first: the lowest sell or the highest buy. At one price, the order that is first in the queue goes first.
3. Each match fills the smaller of the incoming quantity and the **visible** quantity of the resting order.
4. **Own orders.** If the next resting order has the same owner as the incoming order, they don't trade. The resting order is cancelled with a `cancelled` event for its full remaining quantity, and matching goes on.

## Icebergs

An order with `peak` above 0 shows at most `peak` at a time when it rests. The rest is hidden. When its visible part is filled and a hidden part is left, it shows the next part, at most `peak`, and moves to the end of the queue at its price. The same incoming order can match it again there.

An incoming iceberg matches with its full quantity. Only what rests is split into visible and hidden.

## Kinds

- `gtc`: matches, then the remainder rests.
- `ioc`: matches, then the remainder is `killed`.
- `fok`: first adds up the full quantity, visible and hidden, of all crossing resting orders of **other** owners. If that is less than the order, it is `killed` with its full quantity and nothing else happens, so own orders stay too. Otherwise it matches like `gtc`.
- `post`: if any resting order crosses, also an own one, it is rejected with reason `cross`. Otherwise it rests.

## Cancel and amend

- `cancel` removes the order and gives `cancelled <id> <full remaining qty>`.
- `amend` sets a new price and a new full remaining quantity. The peak stays.
  - Same price, and the new quantity is not above the current one: the order keeps its place in the queue. The hidden part shrinks first, the visible part only when nothing hidden is left. The event is `rest <id> <new qty>`.
  - Otherwise the order leaves the book without an event and comes in again as a `gtc` order with the same id, owner, side and peak. It can trade right away.

## Rejects

- `reject <id> duplicate`: a `new` with an id that an earlier `new` used, even if that one was rejected, killed or is long gone.
- `reject <id> unknown`: a `cancel` or `amend` for an order that isn't in the book, or that belongs to someone else.

A duplicate is checked before everything else.

## Depth

`depth` lists the best `n` prices of one side, best first, as `level` events with the sum of the **visible** quantities at that price.

## Rules

- **R1 Trades.** All `trade`, `rest`, `killed` and `cancelled` events are exactly right.
- **R2 Rejects.** All `reject` events are exactly right.
- **R3 Depth.** `depth` is exactly right.
- **R4 Large numbers.** All of this holds for the largest allowed prices and quantities, and for sums of up to 10000 of them.

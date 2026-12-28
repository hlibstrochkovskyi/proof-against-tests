use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{self, Write as _};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct OrderId(String);

impl fmt::Display for OrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Owner(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Buy,
    Sell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OrderKind {
    Gtc,
    Ioc,
    Fok,
    Post,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RejectReason {
    Duplicate,
    Unknown,
    Cross,
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duplicate => f.write_str("duplicate"),
            Self::Unknown => f.write_str("unknown"),
            Self::Cross => f.write_str("cross"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Trade {
        resting: OrderId,
        incoming: OrderId,
        price: u64,
        qty: u64,
    },
    Rest {
        id: OrderId,
        qty: u64,
    },
    Cancelled {
        id: OrderId,
        qty: u64,
    },
    Killed {
        id: OrderId,
        qty: u64,
    },
    Reject {
        id: OrderId,
        reason: RejectReason,
    },
    Level {
        price: u64,
        qty: u128,
    },
}

impl Event {
    fn write_to(&self, out: &mut String) {
        let _ = match self {
            Self::Trade {
                resting,
                incoming,
                price,
                qty,
            } => write!(out, "trade {resting} {incoming} {price} {qty}"),
            Self::Rest { id, qty } => write!(out, "rest {id} {qty}"),
            Self::Cancelled { id, qty } => write!(out, "cancelled {id} {qty}"),
            Self::Killed { id, qty } => write!(out, "killed {id} {qty}"),
            Self::Reject { id, reason } => write!(out, "reject {id} {reason}"),
            Self::Level { price, qty } => write!(out, "level {price} {qty}"),
        };
    }
}

fn format_events(events: &[Event]) -> String {
    if events.is_empty() {
        return "-".to_owned();
    }
    let mut out = String::new();
    for (idx, event) in events.iter().enumerate() {
        if idx > 0 {
            out.push(';');
        }
        event.write_to(&mut out);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    New {
        id: OrderId,
        owner: Owner,
        side: Side,
        price: u64,
        qty: u64,
        kind: OrderKind,
        peak: u64,
    },
    Cancel {
        id: OrderId,
        owner: Owner,
    },
    Amend {
        id: OrderId,
        owner: Owner,
        price: u64,
        qty: u64,
    },
    Depth {
        side: Side,
        n: usize,
    },
}

fn parse_side(token: &str) -> Option<Side> {
    match token {
        "buy" => Some(Side::Buy),
        "sell" => Some(Side::Sell),
        _ => None,
    }
}

fn parse_kind(token: &str) -> Option<OrderKind> {
    match token {
        "gtc" => Some(OrderKind::Gtc),
        "ioc" => Some(OrderKind::Ioc),
        "fok" => Some(OrderKind::Fok),
        "post" => Some(OrderKind::Post),
        _ => None,
    }
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split(' ');
    match parts.next()? {
        "new" => Some(Request::New {
            id: OrderId(parts.next()?.to_owned()),
            owner: Owner(parts.next()?.to_owned()),
            side: parse_side(parts.next()?)?,
            price: parts.next()?.parse().ok()?,
            qty: parts.next()?.parse().ok()?,
            kind: parse_kind(parts.next()?)?,
            peak: parts.next()?.parse().ok()?,
        }),
        "cancel" => Some(Request::Cancel {
            id: OrderId(parts.next()?.to_owned()),
            owner: Owner(parts.next()?.to_owned()),
        }),
        "amend" => Some(Request::Amend {
            id: OrderId(parts.next()?.to_owned()),
            owner: Owner(parts.next()?.to_owned()),
            price: parts.next()?.parse().ok()?,
            qty: parts.next()?.parse().ok()?,
        }),
        "depth" => Some(Request::Depth {
            side: parse_side(parts.next()?)?,
            n: parts.next()?.parse().ok()?,
        }),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Order {
    id: OrderId,
    owner: Owner,
    side: Side,
    price: u64,
    visible: u64,
    hidden: u64,
    peak: u64,
}

impl Order {
    fn total(&self) -> u64 {
        self.visible + self.hidden
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Level {
    visible_total: u128,
    orders: BTreeMap<u64, Order>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct OrderLoc {
    side: Side,
    price: u64,
    seq: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    bids: BTreeMap<u64, Level>,
    asks: BTreeMap<u64, Level>,
    index: HashMap<OrderId, OrderLoc>,
    seen_ids: HashSet<OrderId>,
    next_seq: u64,
}

struct NewGtc {
    id: OrderId,
    owner: Owner,
    side: Side,
    price: u64,
    qty: u64,
    peak: u64,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let Some(req) = parse_request(line) else {
            return "-".to_owned();
        };
        let events = self.process(req);
        format_events(&events)
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    fn side_book(&mut self, side: Side) -> &mut BTreeMap<u64, Level> {
        match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        }
    }

    fn side_book_ref(&self, side: Side) -> &BTreeMap<u64, Level> {
        match side {
            Side::Buy => &self.bids,
            Side::Sell => &self.asks,
        }
    }

    fn crosses(incoming_side: Side, incoming_price: u64, resting_price: u64) -> bool {
        match incoming_side {
            Side::Buy => resting_price <= incoming_price,
            Side::Sell => resting_price >= incoming_price,
        }
    }

    fn has_crossing_order(&self, side: Side, price: u64) -> bool {
        let best_price = match side {
            Side::Buy => self.asks.keys().next().copied(),
            Side::Sell => self.bids.keys().next_back().copied(),
        };
        best_price.is_some_and(|p| Self::crosses(side, price, p))
    }

    fn available_for_fok(&self, side: Side, price: u64, owner: &Owner) -> u128 {
        let opposite = match side {
            Side::Buy => &self.asks,
            Side::Sell => &self.bids,
        };
        let mut total = 0u128;
        let iter: Box<dyn Iterator<Item = (&u64, &Level)>> = match side {
            Side::Buy => Box::new(opposite.iter()),
            Side::Sell => Box::new(opposite.iter().rev()),
        };
        for (&resting_price, level) in iter {
            if !Self::crosses(side, price, resting_price) {
                break;
            }
            for order in level.orders.values() {
                if &order.owner != owner {
                    total += u128::from(order.total());
                }
            }
        }
        total
    }

    fn insert_resting(
        &mut self,
        id: OrderId,
        owner: Owner,
        side: Side,
        price: u64,
        qty: u64,
        peak: u64,
    ) {
        let visible = if peak > 0 && qty > peak { peak } else { qty };
        let hidden = qty - visible;
        let seq = self.alloc_seq();
        let order = Order {
            id: id.clone(),
            owner,
            side,
            price,
            visible,
            hidden,
            peak,
        };
        let level = self.side_book(side).entry(price).or_default();
        level.visible_total += u128::from(visible);
        level.orders.insert(seq, order);
        self.index.insert(id, OrderLoc { side, price, seq });
    }

    fn remove_order(&mut self, id: &OrderId) -> Option<Order> {
        let loc = self.index.remove(id)?;
        let book = self.side_book(loc.side);
        let level = book.get_mut(&loc.price)?;
        let order = level.orders.remove(&loc.seq)?;
        level.visible_total -= u128::from(order.visible);
        if level.orders.is_empty() {
            book.remove(&loc.price);
        }
        Some(order)
    }

    fn match_incoming(
        &mut self,
        id: &OrderId,
        owner: &Owner,
        side: Side,
        price: u64,
        mut remaining: u64,
        events: &mut Vec<Event>,
    ) -> u64 {
        while remaining > 0 {
            let best_price = {
                let opposite = match side {
                    Side::Buy => &self.asks,
                    Side::Sell => &self.bids,
                };
                match side {
                    Side::Buy => opposite.keys().next().copied(),
                    Side::Sell => opposite.keys().next_back().copied(),
                }
            };
            let Some(resting_price) = best_price else {
                break;
            };
            if !Self::crosses(side, price, resting_price) {
                break;
            }
            let (orig_seq, popped) = {
                let opposite = match side {
                    Side::Buy => &mut self.asks,
                    Side::Sell => &mut self.bids,
                };
                let Some(level) = opposite.get_mut(&resting_price) else {
                    break;
                };
                let Some((orig_seq, order)) = level.orders.pop_first() else {
                    opposite.remove(&resting_price);
                    continue;
                };
                level.visible_total -= u128::from(order.visible);
                if level.orders.is_empty() {
                    opposite.remove(&resting_price);
                }
                (orig_seq, order)
            };
            self.index.remove(&popped.id);

            if &popped.owner == owner {
                let qty = popped.total();
                events.push(Event::Cancelled { id: popped.id, qty });
                continue;
            }

            let fill_qty = remaining.min(popped.visible);
            remaining -= fill_qty;
            events.push(Event::Trade {
                resting: popped.id.clone(),
                incoming: id.clone(),
                price: resting_price,
                qty: fill_qty,
            });

            let left_visible = popped.visible - fill_qty;
            if left_visible > 0 {
                let mut updated = popped;
                updated.visible = left_visible;
                let opposite = match side {
                    Side::Buy => &mut self.asks,
                    Side::Sell => &mut self.bids,
                };
                let level = opposite.entry(resting_price).or_default();
                level.visible_total += u128::from(updated.visible);
                self.index.insert(
                    updated.id.clone(),
                    OrderLoc {
                        side: updated.side,
                        price: resting_price,
                        seq: orig_seq,
                    },
                );
                level.orders.insert(orig_seq, updated);
            } else if popped.hidden > 0 {
                let mut reloaded = popped;
                let new_vis = reloaded.hidden.min(reloaded.peak);
                reloaded.visible = new_vis;
                reloaded.hidden -= new_vis;
                let seq = self.alloc_seq();
                let opposite = match side {
                    Side::Buy => &mut self.asks,
                    Side::Sell => &mut self.bids,
                };
                let level = opposite.entry(resting_price).or_default();
                level.visible_total += u128::from(reloaded.visible);
                self.index.insert(
                    reloaded.id.clone(),
                    OrderLoc {
                        side: reloaded.side,
                        price: resting_price,
                        seq,
                    },
                );
                level.orders.insert(seq, reloaded);
            }
        }
        remaining
    }

    fn process_new_gtc(&mut self, order: NewGtc, events: &mut Vec<Event>) {
        let remaining = self.match_incoming(
            &order.id,
            &order.owner,
            order.side,
            order.price,
            order.qty,
            events,
        );
        if remaining > 0 {
            self.insert_resting(
                order.id.clone(),
                order.owner,
                order.side,
                order.price,
                remaining,
                order.peak,
            );
            events.push(Event::Rest {
                id: order.id,
                qty: remaining,
            });
        }
    }

    fn process(&mut self, req: Request) -> Vec<Event> {
        let mut events = Vec::new();
        match req {
            Request::New {
                id,
                owner,
                side,
                price,
                qty,
                kind,
                peak,
            } => {
                if !self.seen_ids.insert(id.clone()) {
                    events.push(Event::Reject {
                        id,
                        reason: RejectReason::Duplicate,
                    });
                    return events;
                }
                match kind {
                    OrderKind::Gtc => {
                        self.process_new_gtc(
                            NewGtc {
                                id,
                                owner,
                                side,
                                price,
                                qty,
                                peak,
                            },
                            &mut events,
                        );
                    }
                    OrderKind::Ioc => {
                        let remaining =
                            self.match_incoming(&id, &owner, side, price, qty, &mut events);
                        if remaining > 0 {
                            events.push(Event::Killed { id, qty: remaining });
                        }
                    }
                    OrderKind::Fok => {
                        let avail = self.available_for_fok(side, price, &owner);
                        if avail < u128::from(qty) {
                            events.push(Event::Killed { id, qty });
                        } else {
                            self.process_new_gtc(
                                NewGtc {
                                    id,
                                    owner,
                                    side,
                                    price,
                                    qty,
                                    peak,
                                },
                                &mut events,
                            );
                        }
                    }
                    OrderKind::Post => {
                        if self.has_crossing_order(side, price) {
                            events.push(Event::Reject {
                                id,
                                reason: RejectReason::Cross,
                            });
                        } else {
                            self.insert_resting(id.clone(), owner, side, price, qty, peak);
                            events.push(Event::Rest { id, qty });
                        }
                    }
                }
            }
            Request::Cancel { id, owner } => {
                let matches_owner = self.index.get(&id).and_then(|loc| {
                    self.side_book_ref(loc.side)
                        .get(&loc.price)
                        .and_then(|level| level.orders.get(&loc.seq))
                        .map(|order| order.owner == owner)
                });
                if matches_owner != Some(true) {
                    events.push(Event::Reject {
                        id,
                        reason: RejectReason::Unknown,
                    });
                    return events;
                }
                if let Some(order) = self.remove_order(&id) {
                    let qty = order.total();
                    events.push(Event::Cancelled { id: order.id, qty });
                }
            }
            Request::Amend {
                id,
                owner,
                price,
                qty,
            } => {
                let existing = self.index.get(&id).and_then(|loc| {
                    self.side_book_ref(loc.side)
                        .get(&loc.price)
                        .and_then(|level| level.orders.get(&loc.seq))
                        .filter(|order| order.owner == owner)
                        .map(|order| (order.price, order.total(), loc.clone()))
                });
                let Some((old_price, old_total, loc)) = existing else {
                    events.push(Event::Reject {
                        id,
                        reason: RejectReason::Unknown,
                    });
                    return events;
                };
                if price == old_price && qty <= old_total {
                    if let Some(level) = self.side_book(loc.side).get_mut(&loc.price)
                        && let Some(order) = level.orders.get_mut(&loc.seq)
                    {
                        let old_vis = order.visible;
                        if qty <= order.visible {
                            order.hidden = 0;
                            order.visible = qty;
                        } else {
                            order.hidden = qty - order.visible;
                        }
                        level.visible_total -= u128::from(old_vis);
                        level.visible_total += u128::from(order.visible);
                    }
                    events.push(Event::Rest { id, qty });
                } else if let Some(order) = self.remove_order(&id) {
                    self.process_new_gtc(
                        NewGtc {
                            id: order.id,
                            owner: order.owner,
                            side: order.side,
                            price,
                            qty,
                            peak: order.peak,
                        },
                        &mut events,
                    );
                }
            }
            Request::Depth { side, n } => {
                let book = self.side_book_ref(side);
                let iter: Box<dyn Iterator<Item = (&u64, &Level)>> = match side {
                    Side::Buy => Box::new(book.iter().rev()),
                    Side::Sell => Box::new(book.iter()),
                };
                for (&price, level) in iter.take(n) {
                    events.push(Event::Level {
                        price,
                        qty: level.visible_total,
                    });
                }
            }
        }
        events
    }
}

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::{self, Write as _};
use std::num::NonZeroU64;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct OrderId(String);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Owner(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Price(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Qty(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Buy,
    Sell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Gtc,
    Ioc,
    Fok,
    Post,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
struct NewOrder {
    id: OrderId,
    owner: Owner,
    side: Side,
    price: Price,
    qty: Qty,
    kind: Kind,
    peak: Option<NonZeroU64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    New(NewOrder),
    Cancel {
        id: OrderId,
        owner: Owner,
    },
    Amend {
        id: OrderId,
        owner: Owner,
        price: Price,
        qty: Qty,
    },
    Depth {
        side: Side,
        limit: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Trade {
        resting: OrderId,
        incoming: OrderId,
        price: Price,
        qty: Qty,
    },
    Rest {
        id: OrderId,
        qty: Qty,
    },
    Cancelled {
        id: OrderId,
        qty: Qty,
    },
    Killed {
        id: OrderId,
        qty: Qty,
    },
    Reject {
        id: OrderId,
        reason: RejectReason,
    },
    Level {
        price: Price,
        qty: u128,
    },
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trade {
                resting,
                incoming,
                price,
                qty,
            } => write!(
                f,
                "trade {} {} {} {}",
                resting.0, incoming.0, price.0, qty.0
            ),
            Self::Rest { id, qty } => write!(f, "rest {} {}", id.0, qty.0),
            Self::Cancelled { id, qty } => write!(f, "cancelled {} {}", id.0, qty.0),
            Self::Killed { id, qty } => write!(f, "killed {} {}", id.0, qty.0),
            Self::Reject { id, reason } => write!(f, "reject {} {reason}", id.0),
            Self::Level { price, qty } => write!(f, "level {} {qty}", price.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RestingOrder {
    id: OrderId,
    owner: Owner,
    side: Side,
    price: Price,
    visible: u64,
    hidden: u64,
    peak: Option<NonZeroU64>,
}

impl RestingOrder {
    fn full_qty(&self) -> u64 {
        self.visible + self.hidden
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct PriceLevel {
    queue: VecDeque<OrderId>,
    visible_total: u128,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    bids: BTreeMap<Price, PriceLevel>,
    asks: BTreeMap<Price, PriceLevel>,
    orders: BTreeMap<OrderId, RestingOrder>,
    seen_ids: BTreeSet<OrderId>,
}

fn parse_side(token: &str) -> Option<Side> {
    match token {
        "buy" => Some(Side::Buy),
        "sell" => Some(Side::Sell),
        _ => None,
    }
}

fn parse_kind(token: &str) -> Option<Kind> {
    match token {
        "gtc" => Some(Kind::Gtc),
        "ioc" => Some(Kind::Ioc),
        "fok" => Some(Kind::Fok),
        "post" => Some(Kind::Post),
        _ => None,
    }
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split_whitespace();
    let cmd = parts.next()?;
    let req = match cmd {
        "new" => {
            let id = OrderId(parts.next()?.to_owned());
            let owner = Owner(parts.next()?.to_owned());
            let side = parse_side(parts.next()?)?;
            let price = Price(parts.next()?.parse().ok()?);
            let qty = Qty(parts.next()?.parse().ok()?);
            let kind = parse_kind(parts.next()?)?;
            let peak_raw: u64 = parts.next()?.parse().ok()?;
            let peak = NonZeroU64::new(peak_raw);
            Request::New(NewOrder {
                id,
                owner,
                side,
                price,
                qty,
                kind,
                peak,
            })
        }
        "cancel" => {
            let id = OrderId(parts.next()?.to_owned());
            let owner = Owner(parts.next()?.to_owned());
            Request::Cancel { id, owner }
        }
        "amend" => {
            let id = OrderId(parts.next()?.to_owned());
            let owner = Owner(parts.next()?.to_owned());
            let price = Price(parts.next()?.parse().ok()?);
            let qty = Qty(parts.next()?.parse().ok()?);
            Request::Amend {
                id,
                owner,
                price,
                qty,
            }
        }
        "depth" => {
            let side = parse_side(parts.next()?)?;
            let limit: usize = parts.next()?.parse().ok()?;
            Request::Depth { side, limit }
        }
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(req)
}

fn format_events(events: &[Event]) -> String {
    if events.is_empty() {
        return "-".to_owned();
    }
    let mut out = String::new();
    for (i, event) in events.iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        let _ = write!(out, "{event}");
    }
    out
}

fn crosses(incoming_side: Side, incoming_price: Price, resting_price: Price) -> bool {
    match incoming_side {
        Side::Buy => resting_price <= incoming_price,
        Side::Sell => resting_price >= incoming_price,
    }
}

fn split_visible_hidden(qty: u64, peak: Option<NonZeroU64>) -> (u64, u64) {
    match peak {
        Some(p) => {
            let visible = qty.min(p.get());
            (visible, qty - visible)
        }
        None => (qty, 0),
    }
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let Some(req) = parse_request(line) else {
            return "-".to_owned();
        };
        let mut events = Vec::new();
        match req {
            Request::New(order) => self.handle_new(order, &mut events),
            Request::Cancel { id, owner } => self.handle_cancel(&id, &owner, &mut events),
            Request::Amend {
                id,
                owner,
                price,
                qty,
            } => self.handle_amend(&id, &owner, price, qty, &mut events),
            Request::Depth { side, limit } => self.handle_depth(side, limit, &mut events),
        }
        format_events(&events)
    }

    fn book(&self, side: Side) -> &BTreeMap<Price, PriceLevel> {
        match side {
            Side::Buy => &self.bids,
            Side::Sell => &self.asks,
        }
    }

    fn book_mut(&mut self, side: Side) -> &mut BTreeMap<Price, PriceLevel> {
        match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        }
    }

    fn opposite(side: Side) -> Side {
        match side {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }

    fn best_opposite_price(&self, incoming_side: Side) -> Option<Price> {
        match incoming_side {
            Side::Buy => self.asks.keys().next().copied(),
            Side::Sell => self.bids.keys().next_back().copied(),
        }
    }

    fn available_for_fok(&self, side: Side, price: Price, owner: &Owner) -> u128 {
        let mut total: u128 = 0;
        let opp_book = self.book(Self::opposite(side));
        for (&resting_price, level) in opp_book {
            if !crosses(side, price, resting_price) {
                continue;
            }
            for resting_id in &level.queue {
                if let Some(order) = self.orders.get(resting_id)
                    && &order.owner != owner
                {
                    total += u128::from(order.full_qty());
                }
            }
        }
        total
    }

    fn handle_new(&mut self, order: NewOrder, events: &mut Vec<Event>) {
        if !self.seen_ids.insert(order.id.clone()) {
            events.push(Event::Reject {
                id: order.id,
                reason: RejectReason::Duplicate,
            });
            return;
        }

        match order.kind {
            Kind::Post => {
                if let Some(best) = self.best_opposite_price(order.side)
                    && crosses(order.side, order.price, best)
                {
                    events.push(Event::Reject {
                        id: order.id,
                        reason: RejectReason::Cross,
                    });
                    return;
                }
                self.rest_order(order, events);
            }
            Kind::Fok => {
                let avail = self.available_for_fok(order.side, order.price, &order.owner);
                if avail < u128::from(order.qty.0) {
                    events.push(Event::Killed {
                        id: order.id,
                        qty: order.qty,
                    });
                    return;
                }
                self.match_and_finish(order, true, events);
            }
            Kind::Gtc => {
                self.match_and_finish(order, true, events);
            }
            Kind::Ioc => {
                self.match_and_finish(order, false, events);
            }
        }
    }

    fn match_and_finish(
        &mut self,
        mut incoming: NewOrder,
        rest_remainder: bool,
        events: &mut Vec<Event>,
    ) {
        let opp_side = Self::opposite(incoming.side);

        while incoming.qty.0 > 0 {
            let Some(best_price) = self.best_opposite_price(incoming.side) else {
                break;
            };
            if !crosses(incoming.side, incoming.price, best_price) {
                break;
            }

            let Some(front_id) = self
                .book(opp_side)
                .get(&best_price)
                .and_then(|level| level.queue.front())
                .cloned()
            else {
                self.book_mut(opp_side).remove(&best_price);
                continue;
            };

            let Some(resting_owner) = self.orders.get(&front_id).map(|o| o.owner.clone()) else {
                self.remove_from_level(opp_side, best_price, &front_id, 0);
                continue;
            };

            if resting_owner == incoming.owner {
                if let Some(removed) = self.orders.remove(&front_id) {
                    let qty = Qty(removed.full_qty());
                    self.remove_from_level(opp_side, best_price, &front_id, removed.visible);
                    events.push(Event::Cancelled {
                        id: removed.id,
                        qty,
                    });
                }
                continue;
            }

            let Some(resting) = self.orders.get_mut(&front_id) else {
                continue;
            };

            let fill = incoming.qty.0.min(resting.visible);
            incoming.qty.0 -= fill;
            resting.visible -= fill;

            let resting_id = resting.id.clone();
            let depleted_visible = resting.visible == 0;
            let replenished = if depleted_visible && resting.hidden > 0 {
                let next_vis = match resting.peak {
                    Some(p) => resting.hidden.min(p.get()),
                    None => resting.hidden,
                };
                resting.visible = next_vis;
                resting.hidden -= next_vis;
                Some(next_vis)
            } else {
                None
            };
            let fully_filled = depleted_visible && replenished.is_none();

            events.push(Event::Trade {
                resting: resting_id.clone(),
                incoming: incoming.id.clone(),
                price: best_price,
                qty: Qty(fill),
            });

            if fully_filled {
                self.orders.remove(&resting_id);
                if let Some(level) = self.book_mut(opp_side).get_mut(&best_price) {
                    level.visible_total -= u128::from(fill);
                    let _ = level.queue.pop_front();
                    if level.queue.is_empty() {
                        self.book_mut(opp_side).remove(&best_price);
                    }
                }
            } else if let Some(next_vis) = replenished {
                if let Some(level) = self.book_mut(opp_side).get_mut(&best_price) {
                    level.visible_total -= u128::from(fill);
                    level.visible_total += u128::from(next_vis);
                    if let Some(popped) = level.queue.pop_front() {
                        level.queue.push_back(popped);
                    }
                }
            } else if let Some(level) = self.book_mut(opp_side).get_mut(&best_price) {
                level.visible_total -= u128::from(fill);
            }
        }

        if incoming.qty.0 > 0 {
            if rest_remainder {
                self.rest_order(incoming, events);
            } else {
                events.push(Event::Killed {
                    id: incoming.id,
                    qty: incoming.qty,
                });
            }
        }
    }

    fn rest_order(&mut self, order: NewOrder, events: &mut Vec<Event>) {
        let (visible, hidden) = split_visible_hidden(order.qty.0, order.peak);
        let resting = RestingOrder {
            id: order.id.clone(),
            owner: order.owner,
            side: order.side,
            price: order.price,
            visible,
            hidden,
            peak: order.peak,
        };
        self.orders.insert(order.id.clone(), resting);
        let level = self.book_mut(order.side).entry(order.price).or_default();
        level.queue.push_back(order.id.clone());
        level.visible_total += u128::from(visible);
        events.push(Event::Rest {
            id: order.id,
            qty: order.qty,
        });
    }

    fn remove_from_level(&mut self, side: Side, price: Price, id: &OrderId, visible: u64) {
        let remove_level = if let Some(level) = self.book_mut(side).get_mut(&price) {
            if let Some(pos) = level.queue.iter().position(|x| x == id) {
                level.queue.remove(pos);
            }
            level.visible_total -= u128::from(visible);
            level.queue.is_empty()
        } else {
            false
        };
        if remove_level {
            self.book_mut(side).remove(&price);
        }
    }

    fn handle_cancel(&mut self, id: &OrderId, owner: &Owner, events: &mut Vec<Event>) {
        let matches_owner = self.orders.get(id).is_some_and(|o| &o.owner == owner);
        if !matches_owner {
            events.push(Event::Reject {
                id: id.clone(),
                reason: RejectReason::Unknown,
            });
            return;
        }
        if let Some(order) = self.orders.remove(id) {
            let qty = Qty(order.full_qty());
            self.remove_from_level(order.side, order.price, &order.id, order.visible);
            events.push(Event::Cancelled { id: order.id, qty });
        }
    }

    fn handle_amend(
        &mut self,
        id: &OrderId,
        owner: &Owner,
        new_price: Price,
        new_qty: Qty,
        events: &mut Vec<Event>,
    ) {
        let Some(existing) = self.orders.get(id) else {
            events.push(Event::Reject {
                id: id.clone(),
                reason: RejectReason::Unknown,
            });
            return;
        };
        if &existing.owner != owner {
            events.push(Event::Reject {
                id: id.clone(),
                reason: RejectReason::Unknown,
            });
            return;
        }

        let old_price = existing.price;
        let old_full = existing.full_qty();
        if new_price == old_price && new_qty.0 <= old_full {
            let delta = old_full - new_qty.0;
            let side = existing.side;
            let vis_reduction = if let Some(order) = self.orders.get_mut(id) {
                if delta <= order.hidden {
                    order.hidden -= delta;
                    0
                } else {
                    let rem = delta - order.hidden;
                    order.hidden = 0;
                    order.visible -= rem;
                    rem
                }
            } else {
                0
            };
            if vis_reduction > 0
                && let Some(level) = self.book_mut(side).get_mut(&old_price)
            {
                level.visible_total -= u128::from(vis_reduction);
            }
            events.push(Event::Rest {
                id: id.clone(),
                qty: new_qty,
            });
            return;
        }

        if let Some(removed) = self.orders.remove(id) {
            self.remove_from_level(removed.side, removed.price, &removed.id, removed.visible);
            let incoming = NewOrder {
                id: removed.id,
                owner: removed.owner,
                side: removed.side,
                price: new_price,
                qty: new_qty,
                kind: Kind::Gtc,
                peak: removed.peak,
            };
            self.match_and_finish(incoming, true, events);
        }
    }

    fn handle_depth(&self, side: Side, limit: usize, events: &mut Vec<Event>) {
        match side {
            Side::Buy => {
                for (&price, level) in self.bids.iter().rev().take(limit) {
                    events.push(Event::Level {
                        price,
                        qty: level.visible_total,
                    });
                }
            }
            Side::Sell => {
                for (&price, level) in self.asks.iter().take(limit) {
                    events.push(Event::Level {
                        price,
                        qty: level.visible_total,
                    });
                }
            }
        }
    }
}

use std::cmp::min;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt::{self, Display};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Side {
    Buy,
    Sell,
}

impl Side {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "buy" => Some(Self::Buy),
            "sell" => Some(Self::Sell),
            _ => None,
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::Buy => Self::Sell,
            Self::Sell => Self::Buy,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Gtc,
    Ioc,
    Fok,
    Post,
}

impl Kind {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "gtc" => Some(Self::Gtc),
            "ioc" => Some(Self::Ioc),
            "fok" => Some(Self::Fok),
            "post" => Some(Self::Post),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Name(String);

impl Name {
    fn parse(token: &str) -> Option<Self> {
        let well_formed =
            (1..=8).contains(&token.len()) && token.chars().all(|c| c.is_ascii_alphanumeric());
        well_formed.then(|| Self(token.to_owned()))
    }
}

impl Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Price(u64);

impl Display for Price {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Qty(u64);

impl Qty {
    fn plus(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    fn minus(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Display for Qty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Duplicate,
    Unknown,
    Cross,
}

impl Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Duplicate => "duplicate",
            Self::Unknown => "unknown",
            Self::Cross => "cross",
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Trade {
        resting: Name,
        incoming: Name,
        price: Price,
        qty: Qty,
    },
    Rest {
        id: Name,
        qty: Qty,
    },
    Cancelled {
        id: Name,
        qty: Qty,
    },
    Killed {
        id: Name,
        qty: Qty,
    },
    Reject {
        id: Name,
        reason: Reason,
    },
    Level {
        price: Price,
        qty: Qty,
    },
}

impl Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trade {
                resting,
                incoming,
                price,
                qty,
            } => write!(f, "trade {resting} {incoming} {price} {qty}"),
            Self::Rest { id, qty } => write!(f, "rest {id} {qty}"),
            Self::Cancelled { id, qty } => write!(f, "cancelled {id} {qty}"),
            Self::Killed { id, qty } => write!(f, "killed {id} {qty}"),
            Self::Reject { id, reason } => write!(f, "reject {id} {reason}"),
            Self::Level { price, qty } => write!(f, "level {price} {qty}"),
        }
    }
}

#[derive(Clone, Debug)]
struct Incoming {
    id: Name,
    owner: Name,
    side: Side,
    price: Price,
    qty: Qty,
    kind: Kind,
    peak: Option<Qty>,
}

#[derive(Clone, Debug)]
struct Resting {
    id: Name,
    owner: Name,
    side: Side,
    price: Price,
    peak: Option<Qty>,
    visible: Qty,
    hidden: Qty,
}

impl Resting {
    fn total(&self) -> Qty {
        self.visible.plus(self.hidden)
    }
}

fn split(total: Qty, peak: Option<Qty>) -> (Qty, Qty) {
    match peak {
        None => (total, Qty(0)),
        Some(peak) => {
            let shown = min(peak, total);
            (shown, total.minus(shown))
        }
    }
}

enum Request {
    New(Incoming),
    Cancel {
        id: Name,
        owner: Name,
    },
    Amend {
        id: Name,
        owner: Name,
        price: Price,
        qty: Qty,
    },
    Depth {
        side: Side,
        n: usize,
    },
}

fn number(token: &str) -> Option<u64> {
    token.parse().ok()
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let tokens: Vec<&str> = line.split(' ').collect();
        match tokens.as_slice() {
            ["new", id, owner, side, price, qty, kind, peak] => {
                let peak = match number(peak)? {
                    0 => None,
                    peak => Some(Qty(peak)),
                };
                Some(Self::New(Incoming {
                    id: Name::parse(id)?,
                    owner: Name::parse(owner)?,
                    side: Side::parse(side)?,
                    price: Price(number(price)?),
                    qty: Qty(number(qty)?),
                    kind: Kind::parse(kind)?,
                    peak,
                }))
            }
            ["cancel", id, owner] => Some(Self::Cancel {
                id: Name::parse(id)?,
                owner: Name::parse(owner)?,
            }),
            ["amend", id, owner, price, qty] => Some(Self::Amend {
                id: Name::parse(id)?,
                owner: Name::parse(owner)?,
                price: Price(number(price)?),
                qty: Qty(number(qty)?),
            }),
            ["depth", side, n] => Some(Self::Depth {
                side: Side::parse(side)?,
                n: usize::try_from(number(n)?).ok()?,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Book {
    bids: BTreeMap<Price, VecDeque<Name>>,
    asks: BTreeMap<Price, VecDeque<Name>>,
    orders: HashMap<Name, Resting>,
}

impl Book {
    fn ladder(&self, side: Side) -> &BTreeMap<Price, VecDeque<Name>> {
        match side {
            Side::Buy => &self.bids,
            Side::Sell => &self.asks,
        }
    }

    fn ladder_mut(&mut self, side: Side) -> &mut BTreeMap<Price, VecDeque<Name>> {
        match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        }
    }

    fn insert(&mut self, resting: Resting) {
        let id = resting.id.clone();
        self.ladder_mut(resting.side)
            .entry(resting.price)
            .or_default()
            .push_back(id.clone());
        self.orders.insert(id, resting);
    }

    fn unlink(&mut self, side: Side, price: Price, id: &Name) {
        let ladder = self.ladder_mut(side);
        let emptied = match ladder.get_mut(&price) {
            Some(queue) => {
                if let Some(at) = queue.iter().position(|queued| queued == id) {
                    queue.remove(at);
                }
                queue.is_empty()
            }
            None => false,
        };
        if emptied {
            ladder.remove(&price);
        }
    }

    fn remove(&mut self, id: &Name) -> Option<Resting> {
        let resting = self.orders.remove(id)?;
        self.unlink(resting.side, resting.price, id);
        Some(resting)
    }

    fn requeue(&mut self, id: &Name) {
        let Some((side, price)) = self.orders.get(id).map(|r| (r.side, r.price)) else {
            return;
        };
        self.unlink(side, price, id);
        self.ladder_mut(side)
            .entry(price)
            .or_default()
            .push_back(id.clone());
    }

    fn front(&self, side: Side, price: Price) -> Option<Name> {
        self.ladder(side).get(&price)?.front().cloned()
    }

    fn best_against(&self, incoming: Side, limit: Price) -> Option<Price> {
        let price = match incoming {
            Side::Buy => self.asks.keys().next().copied()?,
            Side::Sell => self.bids.keys().next_back().copied()?,
        };
        let crosses = match incoming {
            Side::Buy => price <= limit,
            Side::Sell => price >= limit,
        };
        crosses.then_some(price)
    }

    fn crossing(&self, incoming: Side, limit: Price) -> Vec<&Resting> {
        let names: Vec<&Name> = match incoming {
            Side::Buy => self
                .asks
                .range(..=limit)
                .flat_map(|(_, queue)| queue.iter())
                .collect(),
            Side::Sell => self
                .bids
                .range(limit..)
                .flat_map(|(_, queue)| queue.iter())
                .collect(),
        };
        names
            .into_iter()
            .filter_map(|name| self.orders.get(name))
            .collect()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Machine {
    seen: HashSet<Name>,
    book: Book,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let mut events = Vec::new();
        match Request::parse(line) {
            Some(Request::New(order)) => {
                if self.seen.insert(order.id.clone()) {
                    self.submit(order, &mut events);
                } else {
                    events.push(Event::Reject {
                        id: order.id,
                        reason: Reason::Duplicate,
                    });
                }
            }
            Some(Request::Cancel { id, owner }) => self.cancel(&id, &owner, &mut events),
            Some(Request::Amend {
                id,
                owner,
                price,
                qty,
            }) => self.amend(id, owner, price, qty, &mut events),
            Some(Request::Depth { side, n }) => self.depth(side, n, &mut events),
            None => {}
        }
        render(&events)
    }

    fn submit(&mut self, order: Incoming, out: &mut Vec<Event>) {
        match order.kind {
            Kind::Post => {
                if self.book.crossing(order.side, order.price).is_empty() {
                    self.rest(&order, order.qty, out);
                } else {
                    out.push(Event::Reject {
                        id: order.id,
                        reason: Reason::Cross,
                    });
                }
            }
            Kind::Fok if self.other_owner_liquidity(&order) < order.qty => {
                out.push(Event::Killed {
                    id: order.id,
                    qty: order.qty,
                });
            }
            Kind::Fok | Kind::Gtc | Kind::Ioc => {
                let left = self.take(&order, out);
                if !left.is_zero() {
                    if order.kind == Kind::Gtc {
                        self.rest(&order, left, out);
                    } else {
                        out.push(Event::Killed {
                            id: order.id,
                            qty: left,
                        });
                    }
                }
            }
        }
    }

    fn other_owner_liquidity(&self, order: &Incoming) -> Qty {
        self.book
            .crossing(order.side, order.price)
            .into_iter()
            .filter(|resting| resting.owner != order.owner)
            .fold(Qty(0), |sum, resting| sum.plus(resting.total()))
    }

    fn take(&mut self, order: &Incoming, out: &mut Vec<Event>) -> Qty {
        let mut left = order.qty;
        while !left.is_zero() {
            let Some(price) = self.book.best_against(order.side, order.price) else {
                break;
            };
            let Some(name) = self.book.front(order.side.opposite(), price) else {
                break;
            };
            let Some(resting) = self.book.orders.get(&name).cloned() else {
                break;
            };
            if resting.owner == order.owner {
                let total = resting.total();
                self.book.remove(&name);
                out.push(Event::Cancelled {
                    id: resting.id.clone(),
                    qty: total,
                });
                continue;
            }
            let fill = min(left, resting.visible);
            out.push(Event::Trade {
                resting: resting.id.clone(),
                incoming: order.id.clone(),
                price,
                qty: fill,
            });
            left = left.minus(fill);
            let Some(live) = self.book.orders.get_mut(&name) else {
                break;
            };
            live.visible = live.visible.minus(fill);
            if live.visible.is_zero() {
                let (shown, hidden) = split(live.hidden, live.peak);
                live.visible = shown;
                live.hidden = hidden;
                if shown.is_zero() {
                    self.book.remove(&name);
                } else {
                    self.book.requeue(&name);
                }
            }
        }
        left
    }

    fn rest(&mut self, order: &Incoming, qty: Qty, out: &mut Vec<Event>) {
        let (visible, hidden) = split(qty, order.peak);
        self.book.insert(Resting {
            id: order.id.clone(),
            owner: order.owner.clone(),
            side: order.side,
            price: order.price,
            peak: order.peak,
            visible,
            hidden,
        });
        out.push(Event::Rest {
            id: order.id.clone(),
            qty,
        });
    }

    fn cancel(&mut self, id: &Name, owner: &Name, out: &mut Vec<Event>) {
        let Some(total) = self
            .book
            .orders
            .get(id)
            .filter(|resting| resting.owner == *owner)
            .map(Resting::total)
        else {
            out.push(Event::Reject {
                id: id.clone(),
                reason: Reason::Unknown,
            });
            return;
        };
        self.book.remove(id);
        out.push(Event::Cancelled {
            id: id.clone(),
            qty: total,
        });
    }

    fn amend(&mut self, id: Name, owner: Name, price: Price, qty: Qty, out: &mut Vec<Event>) {
        let Some(current) = self
            .book
            .orders
            .get(&id)
            .filter(|resting| resting.owner == owner)
            .cloned()
        else {
            out.push(Event::Reject {
                id,
                reason: Reason::Unknown,
            });
            return;
        };
        if price == current.price && qty <= current.total() {
            let hidden = current.hidden.minus(current.total().minus(qty));
            let visible = qty.minus(hidden);
            if let Some(live) = self.book.orders.get_mut(&id) {
                live.visible = visible;
                live.hidden = hidden;
            }
            out.push(Event::Rest { id, qty });
        } else {
            self.book.remove(&id);
            let order = Incoming {
                id,
                owner,
                side: current.side,
                price,
                qty,
                kind: Kind::Gtc,
                peak: current.peak,
            };
            self.submit(order, out);
        }
    }

    fn depth(&self, side: Side, n: usize, out: &mut Vec<Event>) {
        let ladder = self.book.ladder(side);
        let levels: Vec<(&Price, &VecDeque<Name>)> = match side {
            Side::Buy => ladder.iter().rev().take(n).collect(),
            Side::Sell => ladder.iter().take(n).collect(),
        };
        for (price, queue) in levels {
            let qty = queue
                .iter()
                .filter_map(|id| self.book.orders.get(id))
                .fold(Qty(0), |sum, resting| sum.plus(resting.visible));
            out.push(Event::Level { price: *price, qty });
        }
    }
}

fn render(events: &[Event]) -> String {
    if events.is_empty() {
        return "-".to_owned();
    }
    events
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(";")
}

use proptest::prelude::*;
use solution::Machine;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
struct Order {
    id: String,
    owner: String,
    buy: bool,
    price: u64,
    peak: u64,
    visible: u64,
    hidden: u64,
    seq: u64,
}

impl Order {
    fn total(&self) -> u64 {
        self.visible + self.hidden
    }
}

#[derive(Clone, Debug)]
struct Incoming {
    id: String,
    owner: String,
    buy: bool,
    price: u64,
    qty: u64,
    kind: String,
    peak: u64,
}

#[derive(Default)]
struct Model {
    seen: BTreeSet<String>,
    book: Vec<Order>,
    seq: u64,
}

fn num(token: &str) -> u64 {
    token.parse().unwrap()
}

impl Model {
    fn stamp(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn answer(&mut self, line: &str) -> String {
        let words: Vec<&str> = line.split(' ').collect();
        let events = match words.as_slice() {
            ["new", id, owner, side, price, qty, kind, peak] => {
                let order = Incoming {
                    id: (*id).to_owned(),
                    owner: (*owner).to_owned(),
                    buy: *side == "buy",
                    price: num(price),
                    qty: num(qty),
                    kind: (*kind).to_owned(),
                    peak: num(peak),
                };
                if self.seen.insert(order.id.clone()) {
                    self.submit(&order)
                } else {
                    vec![format!("reject {} duplicate", order.id)]
                }
            }
            ["cancel", id, owner] => self.cancel(id, owner),
            ["amend", id, owner, price, qty] => self.amend(id, owner, num(price), num(qty)),
            ["depth", side, n] => self.depth(*side == "buy", usize::try_from(num(n)).unwrap()),
            _ => Vec::new(),
        };
        if events.is_empty() {
            "-".to_owned()
        } else {
            events.join(";")
        }
    }

    fn cancel(&mut self, id: &str, owner: &str) -> Vec<String> {
        match self
            .book
            .iter()
            .position(|e| e.id == id && e.owner == owner)
        {
            Some(i) => {
                let gone = self.book.remove(i);
                vec![format!("cancelled {} {}", gone.id, gone.total())]
            }
            None => vec![format!("reject {id} unknown")],
        }
    }

    fn amend(&mut self, id: &str, owner: &str, price: u64, qty: u64) -> Vec<String> {
        let Some(i) = self
            .book
            .iter()
            .position(|e| e.id == id && e.owner == owner)
        else {
            return vec![format!("reject {id} unknown")];
        };
        let current = self.book[i].clone();
        if price == current.price && qty <= current.total() {
            let mut cut = current.total() - qty;
            let from_hidden = cut.min(current.hidden);
            cut -= from_hidden;
            let e = &mut self.book[i];
            e.hidden = current.hidden - from_hidden;
            e.visible = current.visible - cut;
            return vec![format!("rest {id} {qty}")];
        }
        self.book.remove(i);
        self.submit(&Incoming {
            id: current.id,
            owner: current.owner,
            buy: current.buy,
            price,
            qty,
            kind: "gtc".to_owned(),
            peak: current.peak,
        })
    }

    fn rest(&mut self, order: &Incoming, qty: u64) -> String {
        let visible = if order.peak == 0 {
            qty
        } else {
            order.peak.min(qty)
        };
        let seq = self.stamp();
        self.book.push(Order {
            id: order.id.clone(),
            owner: order.owner.clone(),
            buy: order.buy,
            price: order.price,
            peak: order.peak,
            visible,
            hidden: qty - visible,
            seq,
        });
        format!("rest {} {}", order.id, qty)
    }

    fn submit(&mut self, order: &Incoming) -> Vec<String> {
        let buy = order.buy;
        let limit = order.price;
        let crosses = move |e: &Order| {
            if buy {
                !e.buy && e.price <= limit
            } else {
                e.buy && e.price >= limit
            }
        };
        if order.kind == "post" {
            if self.book.iter().any(&crosses) {
                return vec![format!("reject {} cross", order.id)];
            }
            return vec![self.rest(order, order.qty)];
        }
        if order.kind == "fok" {
            let other: u64 = self
                .book
                .iter()
                .filter(|e| e.owner != order.owner && crosses(e))
                .map(Order::total)
                .sum();
            if other < order.qty {
                return vec![format!("killed {} {}", order.id, order.qty)];
            }
        }
        let mut events = Vec::new();
        let mut left = order.qty;
        while left > 0 {
            let best = self
                .book
                .iter()
                .enumerate()
                .filter(|(_, e)| crosses(e))
                .min_by_key(|(_, e)| (if buy { e.price } else { u64::MAX - e.price }, e.seq))
                .map(|(i, _)| i);
            let Some(i) = best else { break };
            let resting = self.book[i].clone();
            if resting.owner == order.owner {
                self.book.remove(i);
                events.push(format!("cancelled {} {}", resting.id, resting.total()));
                continue;
            }
            let fill = left.min(resting.visible);
            events.push(format!(
                "trade {} {} {} {}",
                resting.id, order.id, resting.price, fill
            ));
            left -= fill;
            let seq = self.stamp();
            let e = &mut self.book[i];
            e.visible -= fill;
            if e.visible == 0 {
                if e.hidden == 0 {
                    self.book.remove(i);
                } else {
                    let shown = e.peak.min(e.hidden);
                    e.visible = shown;
                    e.hidden -= shown;
                    e.seq = seq;
                }
            }
        }
        if left > 0 {
            if order.kind == "gtc" {
                events.push(self.rest(order, left));
            } else {
                events.push(format!("killed {} {}", order.id, left));
            }
        }
        events
    }

    fn depth(&self, buy: bool, n: usize) -> Vec<String> {
        let mut prices: Vec<u64> = self
            .book
            .iter()
            .filter(|e| e.buy == buy)
            .map(|e| e.price)
            .collect();
        prices.sort_unstable();
        prices.dedup();
        if buy {
            prices.reverse();
        }
        prices
            .into_iter()
            .take(n)
            .map(|price| {
                let qty: u64 = self
                    .book
                    .iter()
                    .filter(|e| e.buy == buy && e.price == price)
                    .map(|e| e.visible)
                    .sum();
                format!("level {price} {qty}")
            })
            .collect()
    }
}

fn side_word(buy: bool) -> &'static str {
    if buy { "buy" } else { "sell" }
}

fn new_line(
    id: u64,
    owner: u64,
    buy: bool,
    price: u64,
    qty: u64,
    kind: usize,
    peak: u64,
) -> String {
    let kind = ["gtc", "ioc", "fok", "post"][kind];
    let peak = if kind == "gtc" || kind == "post" {
        peak
    } else {
        0
    };
    format!(
        "new {id} {owner} {} {price} {qty} {kind} {peak}",
        side_word(buy)
    )
}

fn request(
    prices: Vec<u64>,
    max_qty: u64,
    peaks: Vec<u64>,
    ids: u64,
    depth_weight: u32,
) -> impl Strategy<Value = String> {
    let id = 1..=ids;
    let owner = 1..=3u64;
    let price = prop::sample::select(prices);
    let qty = 1..=max_qty;
    prop_oneof![
        6 => (
            id.clone(),
            owner.clone(),
            any::<bool>(),
            price.clone(),
            qty.clone(),
            0..4usize,
            prop::sample::select(peaks),
        )
            .prop_map(|(id, owner, buy, price, qty, kind, peak)| {
                new_line(id, owner, buy, price, qty, kind, peak)
            }),
        1 => (id.clone(), owner.clone())
            .prop_map(|(id, owner)| format!("cancel {id} {owner}")),
        2 => (id.clone(), owner.clone(), price, qty.clone())
            .prop_map(|(id, owner, price, qty)| format!("amend {id} {owner} {price} {qty}")),
        depth_weight => (any::<bool>(), 0..=4usize)
            .prop_map(|(buy, n)| format!("depth {} {n}", side_word(buy))),
    ]
}

fn stream(
    prices: Vec<u64>,
    max_qty: u64,
    peaks: Vec<u64>,
    ids: u64,
    depth_weight: u32,
) -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(request(prices, max_qty, peaks, ids, depth_weight), 1..60)
}

fn check(lines: &[String]) -> Result<(), TestCaseError> {
    let mut machine = Machine::new();
    let mut model = Model::default();
    for line in lines {
        let got = machine.answer(line);
        let want = model.answer(line);
        prop_assert_eq!(got, want, "on request `{}`", line);
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn r1_trades_rests_killed_and_cancelled_match_the_model(
        lines in stream(vec![90, 100, 110], 10, vec![0, 1, 2, 3, 4, 5], 12, 2)
    ) {
        check(&lines)?;
    }

    #[test]
    fn r2_rejects_match_the_model(
        lines in stream(vec![100, 101], 5, vec![0, 2], 3, 1)
    ) {
        check(&lines)?;
    }

    #[test]
    fn r3_depth_matches_the_model(
        lines in stream(vec![95, 100, 105, 110], 8, vec![0, 3], 10, 12)
    ) {
        check(&lines)?;
    }

    #[test]
    fn r4_largest_numbers_match_the_model(
        lines in stream(
            vec![1, 999_999_999_999, 1_000_000_000_000, 500_000_000_000],
            1_000_000_000_000,
            vec![0, 500_000_000_000, 1_000_000_000_000],
            6,
            2,
        )
    ) {
        check(&lines)?;
    }
}

#[test]
fn r4_ten_thousand_largest_orders_sum_exactly() {
    let mut machine = Machine::new();
    for n in 1..=10_000u64 {
        let got = machine.answer(&format!("new {n} 1 sell 1000000000000 1000000000000 gtc 0"));
        assert_eq!(got, format!("rest {n} 1000000000000"));
    }
    assert_eq!(
        machine.answer("depth sell 1"),
        "level 1000000000000 10000000000000000"
    );
    assert_eq!(
        machine.answer("new 10001 2 buy 1000000000000 1000000000000 fok 0"),
        "trade 1 10001 1000000000000 1000000000000"
    );
    assert_eq!(
        machine.answer("depth sell 1"),
        "level 1000000000000 9999000000000000"
    );
    assert_eq!(machine.answer("depth buy 1"), "-");
}

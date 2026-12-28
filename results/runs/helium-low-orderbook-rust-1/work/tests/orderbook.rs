use proptest::prelude::*;
use solution::Machine;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Buy,
    Sell,
}

impl Side {
    fn as_str(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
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
    fn as_str(self) -> &'static str {
        match self {
            Self::Gtc => "gtc",
            Self::Ioc => "ioc",
            Self::Fok => "fok",
            Self::Post => "post",
        }
    }
}

#[derive(Clone, Debug)]
struct ModelOrder {
    id: String,
    owner: String,
    side: Side,
    price: u64,
    visible: u64,
    hidden: u64,
    peak: u64,
}

impl ModelOrder {
    fn total(&self) -> u64 {
        self.visible + self.hidden
    }
}

struct NewArgs {
    id: String,
    owner: String,
    side: Side,
    price: u64,
    qty: u64,
    kind: Kind,
    peak: u64,
}

#[derive(Default)]
struct Model {
    orders: Vec<ModelOrder>,
    seen: HashSet<String>,
}

impl Model {
    fn answer(&mut self, line: &str) -> String {
        let parts: Vec<&str> = line.split(' ').collect();
        let events = match parts.first().copied() {
            Some("new") => {
                let Some(id) = parts.get(1).map(|s| (*s).to_owned()) else {
                    return "-".to_owned();
                };
                let Some(owner) = parts.get(2).map(|s| (*s).to_owned()) else {
                    return "-".to_owned();
                };
                let side = match parts.get(3).copied() {
                    Some("buy") => Side::Buy,
                    Some("sell") => Side::Sell,
                    _ => return "-".to_owned(),
                };
                let Ok(price) = parts.get(4).unwrap_or(&"").parse::<u64>() else {
                    return "-".to_owned();
                };
                let Ok(qty) = parts.get(5).unwrap_or(&"").parse::<u64>() else {
                    return "-".to_owned();
                };
                let kind = match parts.get(6).copied() {
                    Some("gtc") => Kind::Gtc,
                    Some("ioc") => Kind::Ioc,
                    Some("fok") => Kind::Fok,
                    Some("post") => Kind::Post,
                    _ => return "-".to_owned(),
                };
                let Ok(peak) = parts.get(7).unwrap_or(&"").parse::<u64>() else {
                    return "-".to_owned();
                };
                self.do_new(NewArgs {
                    id,
                    owner,
                    side,
                    price,
                    qty,
                    kind,
                    peak,
                })
            }
            Some("cancel") => {
                let Some(id) = parts.get(1).copied() else {
                    return "-".to_owned();
                };
                let Some(owner) = parts.get(2).copied() else {
                    return "-".to_owned();
                };
                self.do_cancel(id, owner)
            }
            Some("amend") => {
                let Some(id) = parts.get(1).copied() else {
                    return "-".to_owned();
                };
                let Some(owner) = parts.get(2).copied() else {
                    return "-".to_owned();
                };
                let Ok(price) = parts.get(3).unwrap_or(&"").parse::<u64>() else {
                    return "-".to_owned();
                };
                let Ok(qty) = parts.get(4).unwrap_or(&"").parse::<u64>() else {
                    return "-".to_owned();
                };
                self.do_amend(id, owner, price, qty)
            }
            Some("depth") => {
                let side = match parts.get(1).copied() {
                    Some("buy") => Side::Buy,
                    Some("sell") => Side::Sell,
                    _ => return "-".to_owned(),
                };
                let Ok(n) = parts.get(2).unwrap_or(&"").parse::<usize>() else {
                    return "-".to_owned();
                };
                self.do_depth(side, n)
            }
            _ => Vec::new(),
        };
        if events.is_empty() {
            "-".to_owned()
        } else {
            events.join(";")
        }
    }

    fn crosses(side: Side, price: u64, resting_price: u64) -> bool {
        match side {
            Side::Buy => resting_price <= price,
            Side::Sell => resting_price >= price,
        }
    }

    fn best_crossing_idx(&self, side: Side, price: u64) -> Option<usize> {
        let mut best: Option<(usize, u64)> = None;
        for (idx, order) in self.orders.iter().enumerate() {
            if order.side == side || !Self::crosses(side, price, order.price) {
                continue;
            }
            let better = match (best, side) {
                (None, _) => true,
                (Some((_, bp)), Side::Buy) => order.price < bp,
                (Some((_, bp)), Side::Sell) => order.price > bp,
            };
            if better {
                best = Some((idx, order.price));
            }
        }
        best.map(|(idx, _)| idx)
    }

    fn rest_order(
        &mut self,
        id: String,
        owner: String,
        side: Side,
        price: u64,
        qty: u64,
        peak: u64,
    ) {
        let visible = if peak > 0 && qty > peak { peak } else { qty };
        let hidden = qty - visible;
        self.orders.push(ModelOrder {
            id,
            owner,
            side,
            price,
            visible,
            hidden,
            peak,
        });
    }

    fn match_gtc(&mut self, args: NewArgs, events: &mut Vec<String>, rest_remainder: bool) {
        let mut rem = args.qty;
        while rem > 0 {
            let Some(idx) = self.best_crossing_idx(args.side, args.price) else {
                break;
            };
            let mut resting = self.orders.remove(idx);
            if resting.owner == args.owner {
                events.push(format!("cancelled {} {}", resting.id, resting.total()));
                continue;
            }
            let fill = rem.min(resting.visible);
            rem -= fill;
            events.push(format!(
                "trade {} {} {} {}",
                resting.id, args.id, resting.price, fill
            ));
            resting.visible -= fill;
            if resting.visible > 0 {
                self.orders.insert(idx, resting);
            } else if resting.hidden > 0 {
                let next_vis = resting.hidden.min(resting.peak);
                resting.visible = next_vis;
                resting.hidden -= next_vis;
                self.orders.push(resting);
            }
        }
        if rem > 0 {
            if rest_remainder {
                self.rest_order(
                    args.id.clone(),
                    args.owner,
                    args.side,
                    args.price,
                    rem,
                    args.peak,
                );
                events.push(format!("rest {} {rem}", args.id));
            } else {
                events.push(format!("killed {} {rem}", args.id));
            }
        }
    }

    fn do_new(&mut self, args: NewArgs) -> Vec<String> {
        let mut events = Vec::new();
        if !self.seen.insert(args.id.clone()) {
            events.push(format!("reject {} duplicate", args.id));
            return events;
        }
        match args.kind {
            Kind::Gtc => {
                self.match_gtc(args, &mut events, true);
            }
            Kind::Ioc => {
                self.match_gtc(args, &mut events, false);
            }
            Kind::Fok => {
                let avail: u128 = self
                    .orders
                    .iter()
                    .filter(|o| {
                        o.side != args.side
                            && o.owner != args.owner
                            && Self::crosses(args.side, args.price, o.price)
                    })
                    .map(|o| u128::from(o.total()))
                    .sum();
                if avail < u128::from(args.qty) {
                    events.push(format!("killed {} {}", args.id, args.qty));
                } else {
                    self.match_gtc(args, &mut events, true);
                }
            }
            Kind::Post => {
                if self.best_crossing_idx(args.side, args.price).is_some() {
                    events.push(format!("reject {} cross", args.id));
                } else {
                    self.rest_order(
                        args.id.clone(),
                        args.owner,
                        args.side,
                        args.price,
                        args.qty,
                        args.peak,
                    );
                    events.push(format!("rest {} {}", args.id, args.qty));
                }
            }
        }
        events
    }

    fn do_cancel(&mut self, id: &str, owner: &str) -> Vec<String> {
        let pos = self
            .orders
            .iter()
            .position(|o| o.id == id && o.owner == owner);
        let Some(idx) = pos else {
            return vec![format!("reject {id} unknown")];
        };
        let order = self.orders.remove(idx);
        vec![format!("cancelled {} {}", order.id, order.total())]
    }

    fn do_amend(&mut self, id: &str, owner: &str, price: u64, qty: u64) -> Vec<String> {
        let pos = self
            .orders
            .iter()
            .position(|o| o.id == id && o.owner == owner);
        let Some(idx) = pos else {
            return vec![format!("reject {id} unknown")];
        };
        let (same_price, not_above) = match self.orders.get(idx) {
            Some(order) => (order.price == price, qty <= order.total()),
            None => return vec![format!("reject {id} unknown")],
        };
        if same_price && not_above {
            if let Some(order) = self.orders.get_mut(idx) {
                if qty <= order.visible {
                    order.hidden = 0;
                    order.visible = qty;
                } else {
                    order.hidden = qty - order.visible;
                }
            }
            vec![format!("rest {id} {qty}")]
        } else {
            let order = self.orders.remove(idx);
            let mut events = Vec::new();
            self.match_gtc(
                NewArgs {
                    id: order.id,
                    owner: order.owner,
                    side: order.side,
                    price,
                    qty,
                    kind: Kind::Gtc,
                    peak: order.peak,
                },
                &mut events,
                true,
            );
            events
        }
    }

    fn do_depth(&self, side: Side, n: usize) -> Vec<String> {
        let mut levels: BTreeMap<u64, u128> = BTreeMap::new();
        for order in &self.orders {
            if order.side == side {
                *levels.entry(order.price).or_insert(0) += u128::from(order.visible);
            }
        }
        let iter: Box<dyn Iterator<Item = (u64, u128)>> = match side {
            Side::Buy => Box::new(levels.into_iter().rev()),
            Side::Sell => Box::new(levels.into_iter()),
        };
        iter.take(n)
            .map(|(p, q)| format!("level {p} {q}"))
            .collect()
    }
}

fn arb_commands() -> impl Strategy<Value = Vec<String>> {
    let side = prop_oneof![Just(Side::Buy), Just(Side::Sell)];
    let kind = prop_oneof![
        Just(Kind::Gtc),
        Just(Kind::Ioc),
        Just(Kind::Fok),
        Just(Kind::Post)
    ];
    let cmd = prop_oneof![
        (
            1u32..=12,
            1u32..=3,
            side.clone(),
            1u64..=5,
            1u64..=10,
            kind,
            0u64..=4
        )
            .prop_map(|(id, owner, side, price, qty, kind, peak)| {
                let actual_peak = match kind {
                    Kind::Gtc | Kind::Post => peak,
                    Kind::Ioc | Kind::Fok => 0,
                };
                format!(
                    "new o{id} u{owner} {} {price} {qty} {} {actual_peak}",
                    side.as_str(),
                    kind.as_str()
                )
            }),
        (1u32..=12, 1u32..=3).prop_map(|(id, owner)| format!("cancel o{id} u{owner}")),
        (1u32..=12, 1u32..=3, 1u64..=5, 1u64..=10)
            .prop_map(|(id, owner, price, qty)| { format!("amend o{id} u{owner} {price} {qty}") }),
        (side, 0usize..=6).prop_map(|(side, n)| format!("depth {} {n}", side.as_str())),
    ];
    prop::collection::vec(cmd, 0..80)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn matches_model_on_random_sequences(cmds in arb_commands()) {
        let mut machine = Machine::new();
        let mut model = Model::default();
        for cmd in &cmds {
            prop_assert_eq!(machine.answer(cmd), model.answer(cmd), "command: {}", cmd);
        }
    }
}

#[test]
fn iceberg_reload_and_queue_priority() {
    let mut m = Machine::new();
    assert_eq!(m.answer("new a u1 sell 10 10 gtc 3"), "rest a 10");
    assert_eq!(m.answer("new b u2 sell 10 4 gtc 0"), "rest b 4");
    assert_eq!(m.answer("depth sell 2"), "level 10 7");
    assert_eq!(
        m.answer("new c u3 buy 10 8 gtc 0"),
        "trade a c 10 3;trade b c 10 4;trade a c 10 1"
    );
    assert_eq!(m.answer("depth sell 2"), "level 10 2");
    assert_eq!(m.answer("cancel a u1"), "cancelled a 6");
}

#[test]
fn fok_ignores_own_orders_and_counts_hidden() {
    let mut m = Machine::new();
    assert_eq!(m.answer("new a u1 sell 10 5 gtc 0"), "rest a 5");
    assert_eq!(m.answer("new b u2 sell 10 5 gtc 2"), "rest b 5");
    assert_eq!(m.answer("new c u1 buy 10 6 fok 0"), "killed c 6");
    assert_eq!(
        m.answer("new d u1 buy 10 5 fok 0"),
        "cancelled a 5;trade b d 10 2;trade b d 10 2;trade b d 10 1"
    );
    assert_eq!(m.answer("depth sell 1"), "-");
}

#[test]
fn post_rejects_on_own_cross_and_marks_id_used() {
    let mut m = Machine::new();
    assert_eq!(m.answer("new a u1 sell 10 5 gtc 0"), "rest a 5");
    assert_eq!(m.answer("new b u1 buy 10 5 post 0"), "reject b cross");
    assert_eq!(m.answer("new b u2 buy 5 5 gtc 0"), "reject b duplicate");
}

#[test]
fn amend_shrinks_hidden_first_and_reenters_on_grow_or_price_change() {
    let mut m = Machine::new();
    assert_eq!(m.answer("new a u1 sell 10 10 gtc 3"), "rest a 10");
    assert_eq!(m.answer("new b u2 sell 10 2 gtc 0"), "rest b 2");
    assert_eq!(m.answer("amend a u1 10 6"), "rest a 6");
    assert_eq!(m.answer("depth sell 1"), "level 10 5");
    assert_eq!(m.answer("amend a u1 10 2"), "rest a 2");
    assert_eq!(m.answer("depth sell 1"), "level 10 4");
    assert_eq!(m.answer("new c u3 buy 10 1 gtc 0"), "trade a c 10 1");
    assert_eq!(m.answer("amend a u1 10 5"), "rest a 5");
    assert_eq!(m.answer("depth sell 1"), "level 10 5");
}

#[test]
fn large_numbers_and_sums_of_10000() {
    let mut m = Machine::new();
    let max: u64 = 1_000_000_000_000;
    for i in 0..10_000u32 {
        let cmd = format!("new o{i} u1 sell {max} {max} gtc 0");
        assert_eq!(m.answer(&cmd), format!("rest o{i} {max}"));
    }
    let expected_sum = u128::from(max) * 10_000u128;
    assert_eq!(
        m.answer("depth sell 1"),
        format!("level {max} {expected_sum}")
    );
}

#[test]
fn planted_bug_checks_catch_failures() {
    let mut model = Model::default();
    assert_eq!(model.answer("new a u1 sell 10 5 gtc 0"), "rest a 5");
    let r1_wrong = "trade a b 999 5";
    let r1_real = model.answer("new b u2 buy 10 5 gtc 0");
    assert_ne!(r1_real, r1_wrong);

    let r2_wrong = "rest a 5";
    let r2_real = model.answer("new a u1 buy 10 5 gtc 0");
    assert_ne!(r2_real, r2_wrong);

    assert_eq!(model.answer("new c u1 sell 10 5 gtc 2"), "rest c 5");
    let r3_wrong = "level 10 5";
    let r3_real = model.answer("depth sell 1");
    assert_ne!(r3_real, r3_wrong);

    let mut m4 = Machine::new();
    assert_eq!(
        m4.answer("new x u1 sell 1000000000000 1000000000000 gtc 0"),
        "rest x 1000000000000"
    );
    let r4_wrong = "level 1000000000000 0";
    assert_ne!(m4.answer("depth sell 1"), r4_wrong);
}

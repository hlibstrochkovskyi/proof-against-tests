use proptest::prelude::*;
use solution::Machine;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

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
enum Op {
    New {
        id: String,
        owner: String,
        side: Side,
        price: u64,
        qty: u64,
        kind: Kind,
        peak: u64,
    },
    Cancel {
        id: String,
        owner: String,
    },
    Amend {
        id: String,
        owner: String,
        price: u64,
        qty: u64,
    },
    Depth {
        side: Side,
        limit: usize,
    },
}

impl Op {
    fn to_line(&self) -> String {
        match self {
            Self::New {
                id,
                owner,
                side,
                price,
                qty,
                kind,
                peak,
            } => format!(
                "new {id} {owner} {} {price} {qty} {} {peak}",
                side.as_str(),
                kind.as_str()
            ),
            Self::Cancel { id, owner } => format!("cancel {id} {owner}"),
            Self::Amend {
                id,
                owner,
                price,
                qty,
            } => format!("amend {id} {owner} {price} {qty}"),
            Self::Depth { side, limit } => format!("depth {} {limit}", side.as_str()),
        }
    }
}

#[derive(Clone, Debug)]
struct RefOrder {
    id: String,
    owner: String,
    side: Side,
    price: u64,
    visible: u64,
    hidden: u64,
    peak: u64,
    seq: u64,
}

impl RefOrder {
    fn full_qty(&self) -> u64 {
        self.visible + self.hidden
    }
}

struct Incoming {
    id: String,
    owner: String,
    side: Side,
    price: u64,
    qty: u64,
    peak: u64,
}

#[derive(Default)]
struct RefBook {
    orders: Vec<RefOrder>,
    seen: BTreeSet<String>,
    next_seq: u64,
}

impl RefBook {
    fn next_seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }

    fn crosses(side: Side, incoming_price: u64, resting_price: u64) -> bool {
        match side {
            Side::Buy => resting_price <= incoming_price,
            Side::Sell => resting_price >= incoming_price,
        }
    }

    fn best_crossing_idx(&self, incoming_side: Side, incoming_price: u64) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (i, o) in self.orders.iter().enumerate() {
            if o.side == incoming_side {
                continue;
            }
            if !Self::crosses(incoming_side, incoming_price, o.price) {
                continue;
            }
            let better = match best {
                None => true,
                Some(bi) => {
                    let Some(bo) = self.orders.get(bi) else {
                        continue;
                    };
                    match incoming_side {
                        Side::Buy => (o.price, o.seq) < (bo.price, bo.seq),
                        Side::Sell => {
                            (std::cmp::Reverse(o.price), o.seq)
                                < (std::cmp::Reverse(bo.price), bo.seq)
                        }
                    }
                }
            };
            if better {
                best = Some(i);
            }
        }
        best
    }

    fn rest_order(&mut self, inc: Incoming, events: &mut Vec<String>) {
        let (visible, hidden) = if inc.peak > 0 {
            let v = inc.qty.min(inc.peak);
            (v, inc.qty - v)
        } else {
            (inc.qty, 0)
        };
        let seq = self.next_seq();
        events.push(format!("rest {} {}", inc.id, inc.qty));
        self.orders.push(RefOrder {
            id: inc.id,
            owner: inc.owner,
            side: inc.side,
            price: inc.price,
            visible,
            hidden,
            peak: inc.peak,
            seq,
        });
    }

    fn match_order(&mut self, mut inc: Incoming, rest_remainder: bool, events: &mut Vec<String>) {
        while inc.qty > 0 {
            let Some(idx) = self.best_crossing_idx(inc.side, inc.price) else {
                break;
            };
            let is_own = self.orders.get(idx).is_some_and(|o| o.owner == inc.owner);
            if is_own {
                let removed = self.orders.swap_remove(idx);
                events.push(format!("cancelled {} {}", removed.id, removed.full_qty()));
                continue;
            }

            let Some(resting) = self.orders.get_mut(idx) else {
                break;
            };
            let fill = inc.qty.min(resting.visible);
            inc.qty -= fill;
            resting.visible -= fill;
            let resting_id = resting.id.clone();
            let resting_price = resting.price;
            let empty_vis = resting.visible == 0;
            let has_hidden = resting.hidden > 0;
            events.push(format!(
                "trade {resting_id} {} {resting_price} {fill}",
                inc.id
            ));

            if empty_vis {
                if has_hidden {
                    let next_seq = self.next_seq();
                    if let Some(r) = self.orders.get_mut(idx) {
                        let next_vis = if r.peak > 0 {
                            r.hidden.min(r.peak)
                        } else {
                            r.hidden
                        };
                        r.visible = next_vis;
                        r.hidden -= next_vis;
                        r.seq = next_seq;
                    }
                } else {
                    self.orders.swap_remove(idx);
                }
            }
        }

        if inc.qty > 0 {
            if rest_remainder {
                self.rest_order(inc, events);
            } else {
                events.push(format!("killed {} {}", inc.id, inc.qty));
            }
        }
    }

    fn step(&mut self, op: &Op) -> String {
        let mut events = Vec::new();
        match op {
            Op::New {
                id,
                owner,
                side,
                price,
                qty,
                kind,
                peak,
            } => {
                if self.seen.insert(id.clone()) {
                    let inc = Incoming {
                        id: id.clone(),
                        owner: owner.clone(),
                        side: *side,
                        price: *price,
                        qty: *qty,
                        peak: *peak,
                    };
                    match kind {
                        Kind::Post => {
                            if self.best_crossing_idx(*side, *price).is_some() {
                                events.push(format!("reject {id} cross"));
                            } else {
                                self.rest_order(inc, &mut events);
                            }
                        }
                        Kind::Fok => {
                            let avail: u128 = self
                                .orders
                                .iter()
                                .filter(|o| {
                                    o.side != *side
                                        && Self::crosses(*side, *price, o.price)
                                        && o.owner != *owner
                                })
                                .map(|o| u128::from(o.full_qty()))
                                .sum();
                            if avail < u128::from(*qty) {
                                events.push(format!("killed {id} {qty}"));
                            } else {
                                self.match_order(inc, true, &mut events);
                            }
                        }
                        Kind::Gtc => {
                            self.match_order(inc, true, &mut events);
                        }
                        Kind::Ioc => {
                            self.match_order(inc, false, &mut events);
                        }
                    }
                } else {
                    events.push(format!("reject {id} duplicate"));
                }
            }
            Op::Cancel { id, owner } => {
                if let Some(pos) = self
                    .orders
                    .iter()
                    .position(|o| &o.id == id && &o.owner == owner)
                {
                    let removed = self.orders.swap_remove(pos);
                    events.push(format!("cancelled {} {}", removed.id, removed.full_qty()));
                } else {
                    events.push(format!("reject {id} unknown"));
                }
            }
            Op::Amend {
                id,
                owner,
                price,
                qty,
            } => {
                if let Some(pos) = self
                    .orders
                    .iter()
                    .position(|o| &o.id == id && &o.owner == owner)
                {
                    let same_price_not_larger = self
                        .orders
                        .get(pos)
                        .is_some_and(|o| o.price == *price && *qty <= o.full_qty());
                    if same_price_not_larger {
                        if let Some(o) = self.orders.get_mut(pos) {
                            let delta = o.full_qty() - *qty;
                            if delta <= o.hidden {
                                o.hidden -= delta;
                            } else {
                                let rem = delta - o.hidden;
                                o.hidden = 0;
                                o.visible -= rem;
                            }
                        }
                        events.push(format!("rest {id} {qty}"));
                    } else {
                        let removed = self.orders.swap_remove(pos);
                        self.match_order(
                            Incoming {
                                id: removed.id,
                                owner: removed.owner,
                                side: removed.side,
                                price: *price,
                                qty: *qty,
                                peak: removed.peak,
                            },
                            true,
                            &mut events,
                        );
                    }
                } else {
                    events.push(format!("reject {id} unknown"));
                }
            }
            Op::Depth { side, limit } => {
                let mut levels: BTreeMap<u64, u128> = BTreeMap::new();
                for o in &self.orders {
                    if o.side == *side {
                        *levels.entry(o.price).or_insert(0) += u128::from(o.visible);
                    }
                }
                match side {
                    Side::Buy => {
                        for (p, q) in levels.into_iter().rev().take(*limit) {
                            events.push(format!("level {p} {q}"));
                        }
                    }
                    Side::Sell => {
                        for (p, q) in levels.into_iter().take(*limit) {
                            events.push(format!("level {p} {q}"));
                        }
                    }
                }
            }
        }
        if events.is_empty() {
            "-".to_owned()
        } else {
            let mut out = String::new();
            for (i, e) in events.iter().enumerate() {
                if i > 0 {
                    out.push(';');
                }
                let _ = write!(out, "{e}");
            }
            out
        }
    }
}

type Runner = fn(&mut Machine, &str) -> String;

fn real_runner(m: &mut Machine, line: &str) -> String {
    m.answer(line)
}

fn is_trade_family(s: &str) -> bool {
    s == "-"
        || s.split(';').all(|ev| {
            ev.starts_with("trade ")
                || ev.starts_with("rest ")
                || ev.starts_with("killed ")
                || ev.starts_with("cancelled ")
        })
}

fn is_reject_event(s: &str) -> bool {
    s.starts_with("reject ")
}

fn check_r1_trades(runner: Runner, ops: &[Op]) -> Option<(usize, String, String)> {
    let mut m = Machine::new();
    let mut r = RefBook::default();
    for (i, op) in ops.iter().enumerate() {
        let line = op.to_line();
        let got = runner(&mut m, &line);
        let exp = r.step(op);
        if !matches!(op, Op::Depth { .. })
            && (is_trade_family(&exp) || is_trade_family(&got))
            && !is_reject_event(&exp)
            && !is_reject_event(&got)
            && got != exp
        {
            return Some((i, exp, got));
        }
    }
    None
}

fn check_r2_rejects(runner: Runner, ops: &[Op]) -> Option<(usize, String, String)> {
    let mut m = Machine::new();
    let mut r = RefBook::default();
    for (i, op) in ops.iter().enumerate() {
        let line = op.to_line();
        let got = runner(&mut m, &line);
        let exp = r.step(op);
        if (is_reject_event(&exp) || is_reject_event(&got)) && got != exp {
            return Some((i, exp, got));
        }
    }
    None
}

fn check_r3_depth(runner: Runner, ops: &[Op]) -> Option<(usize, String, String)> {
    let mut m = Machine::new();
    let mut r = RefBook::default();
    for (i, op) in ops.iter().enumerate() {
        let line = op.to_line();
        let got = runner(&mut m, &line);
        let exp = r.step(op);
        if matches!(op, Op::Depth { .. }) && got != exp {
            return Some((i, exp, got));
        }
    }
    None
}

fn check_all(runner: Runner, ops: &[Op]) -> Option<(usize, String, String)> {
    let mut m = Machine::new();
    let mut r = RefBook::default();
    for (i, op) in ops.iter().enumerate() {
        let line = op.to_line();
        let got = runner(&mut m, &line);
        let exp = r.step(op);
        if got != exp {
            return Some((i, exp, got));
        }
    }
    None
}

fn op_strategy(large: bool) -> impl Strategy<Value = Vec<Op>> {
    let id = (1_u8..=12).prop_map(|n| format!("o{n}"));
    let owner = (1_u8..=3).prop_map(|n| format!("u{n}"));
    let side = prop_oneof![Just(Side::Buy), Just(Side::Sell)];
    let kind = prop_oneof![
        Just(Kind::Gtc),
        Just(Kind::Ioc),
        Just(Kind::Fok),
        Just(Kind::Post),
    ];
    let price = if large {
        prop_oneof![
            Just(1_000_000_000_000_u64),
            Just(999_999_999_999_u64),
            Just(999_999_999_998_u64),
            Just(500_000_000_000_u64),
        ]
        .boxed()
    } else {
        (98_u64..=103).boxed()
    };
    let qty = if large {
        prop_oneof![
            Just(1_000_000_000_000_u64),
            Just(500_000_000_000_u64),
            Just(250_000_000_000_u64),
            Just(1_u64),
        ]
        .boxed()
    } else {
        (1_u64..=15).boxed()
    };
    let peak_raw = if large {
        prop_oneof![
            Just(0_u64),
            Just(1_000_000_000_000_u64),
            Just(300_000_000_000_u64),
            Just(100_000_000_000_u64),
        ]
        .boxed()
    } else {
        (0_u64..=5).boxed()
    };

    let new_op = (
        id.clone(),
        owner.clone(),
        side.clone(),
        price.clone(),
        qty.clone(),
        kind,
        peak_raw,
    )
        .prop_map(|(id, owner, side, price, qty, kind, peak_raw)| {
            let peak = match kind {
                Kind::Gtc | Kind::Post => peak_raw,
                Kind::Ioc | Kind::Fok => 0,
            };
            Op::New {
                id,
                owner,
                side,
                price,
                qty,
                kind,
                peak,
            }
        });
    let cancel_op = (id.clone(), owner.clone()).prop_map(|(id, owner)| Op::Cancel { id, owner });
    let amend_op = (id, owner, price, qty).prop_map(|(id, owner, price, qty)| Op::Amend {
        id,
        owner,
        price,
        qty,
    });
    let depth_op = (side, 0_usize..=6).prop_map(|(side, limit)| Op::Depth { side, limit });

    let single = prop_oneof![
        5 => new_op,
        2 => cancel_op,
        2 => amend_op,
        2 => depth_op,
    ];
    prop::collection::vec(single, 1..60)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn r1_trades_random(ops in op_strategy(false)) {
        prop_assert_eq!(check_r1_trades(real_runner, &ops), None);
    }

    #[test]
    fn r2_rejects_random(ops in op_strategy(false)) {
        prop_assert_eq!(check_r2_rejects(real_runner, &ops), None);
    }

    #[test]
    fn r3_depth_random(ops in op_strategy(false)) {
        prop_assert_eq!(check_r3_depth(real_runner, &ops), None);
    }

    #[test]
    fn r4_large_numbers_random(ops in op_strategy(true)) {
        prop_assert_eq!(check_all(real_runner, &ops), None);
    }
}

#[test]
fn r4_ten_thousand_max_orders_depth_and_fok() {
    let max_val: u64 = 1_000_000_000_000;
    let mut m = Machine::new();
    for i in 0_u32..10_000 {
        let line = format!("new a{i} u1 sell {max_val} {max_val} gtc 0");
        assert_eq!(m.answer(&line), format!("rest a{i} {max_val}"));
    }
    assert_eq!(
        m.answer("depth sell 1"),
        format!("level {max_val} 10000000000000000")
    );
    assert_eq!(
        m.answer(&format!("new b1 u2 buy {max_val} {max_val} fok 0")),
        format!("trade a0 b1 {max_val} {max_val}")
    );
    assert_eq!(
        m.answer("depth sell 1"),
        format!("level {max_val} 9999000000000000")
    );
}

#[test]
fn planted_bug_caught_r1() {
    fn buggy_r1(m: &mut Machine, line: &str) -> String {
        let res = m.answer(line);
        if res.starts_with("trade ") {
            "-".to_owned()
        } else {
            res
        }
    }
    let ops = [
        Op::New {
            id: "s1".to_owned(),
            owner: "u1".to_owned(),
            side: Side::Sell,
            price: 100,
            qty: 5,
            kind: Kind::Gtc,
            peak: 0,
        },
        Op::New {
            id: "b1".to_owned(),
            owner: "u2".to_owned(),
            side: Side::Buy,
            price: 100,
            qty: 5,
            kind: Kind::Gtc,
            peak: 0,
        },
    ];
    assert!(check_r1_trades(buggy_r1, &ops).is_some());
}

#[test]
fn planted_bug_caught_r2() {
    fn buggy_r2(m: &mut Machine, line: &str) -> String {
        let res = m.answer(line);
        if res.starts_with("reject ") {
            "-".to_owned()
        } else {
            res
        }
    }
    let ops = [Op::Cancel {
        id: "missing".to_owned(),
        owner: "u1".to_owned(),
    }];
    assert!(check_r2_rejects(buggy_r2, &ops).is_some());
}

#[test]
fn planted_bug_caught_r3() {
    fn buggy_r3(m: &mut Machine, line: &str) -> String {
        let res = m.answer(line);
        if res.starts_with("level ") {
            "-".to_owned()
        } else {
            res
        }
    }
    let ops = [
        Op::New {
            id: "s1".to_owned(),
            owner: "u1".to_owned(),
            side: Side::Sell,
            price: 100,
            qty: 10,
            kind: Kind::Gtc,
            peak: 3,
        },
        Op::Depth {
            side: Side::Sell,
            limit: 1,
        },
    ];
    assert!(check_r3_depth(buggy_r3, &ops).is_some());
}

#[test]
fn planted_bug_caught_r4() {
    fn buggy_r4(m: &mut Machine, line: &str) -> String {
        let res = m.answer(line);
        if let Some(rest) = res.strip_prefix("level 1000000000000 ")
            && let Ok(v) = rest.parse::<u128>()
        {
            let truncated = v % u128::from(u32::MAX);
            return format!("level 1000000000000 {truncated}");
        }
        res
    }
    let max_val: u64 = 1_000_000_000_000;
    let ops = [
        Op::New {
            id: "s1".to_owned(),
            owner: "u1".to_owned(),
            side: Side::Sell,
            price: max_val,
            qty: max_val,
            kind: Kind::Gtc,
            peak: 0,
        },
        Op::Depth {
            side: Side::Sell,
            limit: 1,
        },
    ];
    assert!(check_all(buggy_r4, &ops).is_some());
}

#[test]
fn edge_cases_iceberg_stp_fok_post_amend() {
    let mut m = Machine::new();

    assert_eq!(m.answer("new s1 u1 sell 100 10 gtc 3"), "rest s1 10");
    assert_eq!(m.answer("new s2 u2 sell 100 2 gtc 0"), "rest s2 2");
    assert_eq!(m.answer("depth sell 5"), "level 100 5");
    assert_eq!(
        m.answer("new b1 u3 buy 100 7 ioc 0"),
        "trade s1 b1 100 3;trade s2 b1 100 2;trade s1 b1 100 2"
    );
    assert_eq!(m.answer("depth sell 5"), "level 100 1");

    assert_eq!(m.answer("new b2 u1 buy 100 10 fok 0"), "killed b2 10");
    assert_eq!(m.answer("depth sell 5"), "level 100 1");

    assert_eq!(m.answer("new b3 u1 buy 100 1 post 0"), "reject b3 cross");
    assert_eq!(m.answer("new b3 u1 buy 90 1 post 0"), "reject b3 duplicate");
    assert_eq!(
        m.answer("new b3 u1 buy 100 1 post 0"),
        "reject b3 duplicate"
    );

    assert_eq!(
        m.answer("new b4 u1 buy 100 1 ioc 0"),
        "cancelled s1 5;killed b4 1"
    );
    assert_eq!(m.answer("depth sell 5"), "-");

    assert_eq!(m.answer("new a1 u1 sell 100 10 gtc 4"), "rest a1 10");
    assert_eq!(m.answer("new a2 u2 sell 100 5 gtc 0"), "rest a2 5");
    assert_eq!(m.answer("amend a1 u1 100 6"), "rest a1 6");
    assert_eq!(m.answer("depth sell 5"), "level 100 9");
    assert_eq!(m.answer("amend a1 u1 100 3"), "rest a1 3");
    assert_eq!(m.answer("depth sell 5"), "level 100 8");
    assert_eq!(
        m.answer("new buy1 u3 buy 100 4 ioc 0"),
        "trade a1 buy1 100 3;trade a2 buy1 100 1"
    );
    assert_eq!(m.answer("amend a2 u2 100 6"), "rest a2 6");
    assert_eq!(m.answer("cancel a2 u1"), "reject a2 unknown");
    assert_eq!(m.answer("cancel a2 u2"), "cancelled a2 6");
}

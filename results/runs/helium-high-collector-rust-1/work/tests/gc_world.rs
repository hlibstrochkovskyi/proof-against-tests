use proptest::prelude::*;
use solution::Machine;

const NUM_WORDS: usize = 128;
const MAX_OBJECTS: usize = 16;
const MAX_HELD: usize = 6;
const MAX_APP_STEPS: usize = 40;
const MAX_COLLECT_STEPS: usize = 4000;
const MAX_COLLECT_NO_PAUSE: usize = 1500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    Protocol,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Violation {
    rule: Rule,
    detail: String,
}

impl Violation {
    fn new(rule: Rule, detail: impl Into<String>) -> Self {
        Self {
            rule,
            detail: detail.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppReqKind {
    Init,
    Read {
        obj: usize,
        field: usize,
    },
    Write {
        obj: usize,
        field: usize,
        val: usize,
    },
    New,
    Drop {
        obj: usize,
    },
    Rest,
}

#[derive(Clone, Debug)]
struct AppInFlight {
    kind: AppReqKind,
    out: String,
    steps: usize,
    seen_field_vals: u32,
    saw_read: Option<(usize, u64)>,
    saw_take: Option<(usize, u64)>,
    writes: usize,
}

struct AppThread {
    id: usize,
    machine: Machine,
    inited: bool,
    held: u32,
    in_flight: Option<AppInFlight>,
}

struct ColInFlight {
    out: String,
    steps: usize,
    no_pause: usize,
}

struct Collector {
    machine: Machine,
    inited: bool,
    in_flight: Option<ColInFlight>,
    prev_garbage: Option<(u32, [u64; MAX_OBJECTS + 1])>,
    cur_garbage: Option<(u32, [u64; MAX_OBJECTS + 1])>,
    completed_collects: usize,
    max_steps: usize,
    max_no_pause: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    CollectorSkipFree,
    CollectorDoubleFree,
    CollectorPauseOverLimit,
    CollectorNoPauseOverLimit,
    CollectorSkipHeldLoad,
    CollectorSkipShadeLoad,
    AppSkipSeqInRead,
    AppSkipTakenToggleInNew,
    AppCorruptReadAnswer,
    AppDoublePutInWrite,
    AppMutateFieldInRest,
    AppSpinOverLimit,
}

struct FaultState {
    fault: Fault,
    counter: usize,
    skip_next_held_is_zero: bool,
    extra_put_target: Option<(usize, usize, usize)>,
}

impl FaultState {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            counter: 0,
            skip_next_held_is_zero: false,
            extra_put_target: None,
        }
    }
}

struct World {
    apps_count: usize,
    objects: usize,
    words: [u32; NUM_WORDS],
    fields: [[usize; 2]; MAX_OBJECTS + 1],
    free: [bool; MAX_OBJECTS + 1],
    free_epoch: [u64; MAX_OBJECTS + 1],
    apps: Vec<AppThread>,
    collector: Collector,
    take_cursor: usize,
    col_fault: FaultState,
    app_faults: Vec<FaultState>,
}

impl World {
    fn new(apps_count: usize, objects: usize) -> Self {
        Self::with_ids_and_fault(
            apps_count,
            objects,
            &(1..=apps_count).collect::<Vec<_>>(),
            Fault::None,
        )
    }

    fn with_fault(apps_count: usize, objects: usize, fault: Fault) -> Self {
        Self::with_ids_and_fault(
            apps_count,
            objects,
            &(1..=apps_count).collect::<Vec<_>>(),
            fault,
        )
    }

    fn with_ids_and_fault(apps_count: usize, objects: usize, ids: &[usize], fault: Fault) -> Self {
        assert!((1..=4).contains(&apps_count));
        assert!((4..=MAX_OBJECTS).contains(&objects));
        assert_eq!(ids.len(), apps_count);

        let mut free = [false; MAX_OBJECTS + 1];
        for slot in &mut free[2..=objects] {
            *slot = true;
        }
        let apps = ids
            .iter()
            .map(|&id| AppThread {
                id,
                machine: Machine::new(),
                inited: false,
                held: 1u32 << 1,
                in_flight: None,
            })
            .collect();
        let app_faults = (0..apps_count).map(|_| FaultState::new(fault)).collect();
        Self {
            apps_count,
            objects,
            words: [0; NUM_WORDS],
            fields: [[0; 2]; MAX_OBJECTS + 1],
            free,
            free_epoch: [0; MAX_OBJECTS + 1],
            apps,
            collector: Collector {
                machine: Machine::new(),
                inited: false,
                in_flight: None,
                prev_garbage: None,
                cur_garbage: None,
                completed_collects: 0,
                max_steps: 0,
                max_no_pause: 0,
            },
            take_cursor: 2,
            col_fault: FaultState::new(fault),
            app_faults,
        }
    }

    fn free_count(&self) -> usize {
        (2..=self.objects).filter(|&o| self.free[o]).count()
    }

    fn in_flight_new_count(&self) -> usize {
        self.apps
            .iter()
            .filter(|a| matches!(a.in_flight, Some(ref r) if r.kind == AppReqKind::New && r.saw_take.is_none()))
            .count()
    }

    fn held_objects(&self, app_idx: usize) -> Vec<usize> {
        (1..=self.objects)
            .filter(|&o| (self.apps[app_idx].held & (1u32 << o)) != 0)
            .collect()
    }

    fn reachable_from(&self, mut roots: u32) -> u32 {
        let mut queue = roots;
        while queue != 0 {
            let bit = usize::try_from(queue.trailing_zeros()).unwrap();
            queue &= !(1u32 << bit);
            if bit >= 1 && bit <= self.objects {
                for f in 0..2 {
                    let v = self.fields[bit][f];
                    if v >= 1 && v <= self.objects && (roots & (1u32 << v)) == 0 {
                        roots |= 1u32 << v;
                        queue |= 1u32 << v;
                    }
                }
            }
        }
        roots
    }

    fn live_mask(&self) -> u32 {
        let mut roots = 1u32 << 1;
        for app in &self.apps {
            roots |= app.held;
        }
        self.reachable_from(roots)
    }

    fn protected_mask(&self) -> u32 {
        let mut roots = 1u32 << 1;
        for app in &self.apps {
            roots |= app.held;
            if let Some(ref req) = app.in_flight {
                if let Some((o, _)) = req.saw_read {
                    roots |= 1u32 << o;
                }
                if let Some((o, _)) = req.saw_take {
                    roots |= 1u32 << o;
                }
            }
        }
        self.reachable_from(roots)
    }

    fn garbage_mask(&self) -> u32 {
        let protected = self.protected_mask();
        let mut mask = 0u32;
        for (o, &is_free) in self.free.iter().enumerate().take(self.objects + 1).skip(1) {
            if !is_free && (protected & (1u32 << o)) == 0 {
                mask |= 1u32 << o;
            }
        }
        mask
    }

    fn record_field_change(&mut self, obj: usize, field: usize, new_val: usize) {
        for app in &mut self.apps {
            if let Some(ref mut req) = app.in_flight
                && req.kind == (AppReqKind::Read { obj, field })
            {
                req.seen_field_vals |= 1u32 << new_val;
            }
        }
    }

    fn start_app_init(&mut self, app_idx: usize) {
        let app = &mut self.apps[app_idx];
        assert!(!app.inited && app.in_flight.is_none());
        let line = format!("app {} {} {}", app.id, self.apps_count, self.objects);
        let out = app.machine.answer(&line);
        app.in_flight = Some(AppInFlight {
            kind: AppReqKind::Init,
            out,
            steps: 0,
            seen_field_vals: 0,
            saw_read: None,
            saw_take: None,
            writes: 0,
        });
    }

    fn start_collector_init(&mut self) {
        assert!(!self.collector.inited && self.collector.in_flight.is_none());
        let line = format!("collector {} {}", self.apps_count, self.objects);
        let out = self.collector.machine.answer(&line);
        self.collector.in_flight = Some(ColInFlight {
            out,
            steps: 0,
            no_pause: 0,
        });
    }

    fn init_all(&mut self) -> Result<(), Violation> {
        self.start_collector_init();
        while self.collector.in_flight.is_some() {
            self.step_collector()?;
        }
        for i in 0..self.apps_count {
            self.start_app_init(i);
            while self.apps[i].in_flight.is_some() {
                self.step_app(i)?;
            }
        }
        Ok(())
    }

    fn start_app_req(&mut self, app_idx: usize, kind: AppReqKind) {
        let cur_val = match kind {
            AppReqKind::Read { obj, field } => self.fields[obj][field],
            AppReqKind::Init
            | AppReqKind::Write { .. }
            | AppReqKind::New
            | AppReqKind::Drop { .. }
            | AppReqKind::Rest => 0,
        };
        let app = &mut self.apps[app_idx];
        assert!(app.inited && app.in_flight.is_none());
        let line = match kind {
            AppReqKind::Init => unreachable!(),
            AppReqKind::Read { obj, field } => format!("read {obj} {field}"),
            AppReqKind::Write { obj, field, val } => format!("write {obj} {field} {val}"),
            AppReqKind::New => "new".to_owned(),
            AppReqKind::Drop { obj } => {
                if obj != 1 {
                    app.held &= !(1u32 << obj);
                }
                format!("drop {obj}")
            }
            AppReqKind::Rest => "rest".to_owned(),
        };
        let out = app.machine.answer(&line);
        app.in_flight = Some(AppInFlight {
            kind,
            out,
            steps: 0,
            seen_field_vals: 1u32 << cur_val,
            saw_read: None,
            saw_take: None,
            writes: 0,
        });
    }

    fn start_collect(&mut self) {
        assert!(self.collector.inited && self.collector.in_flight.is_none());
        let garbage = self.garbage_mask();
        self.collector.cur_garbage = Some((garbage, self.free_epoch));
        let out = self.collector.machine.answer("collect");
        self.collector.in_flight = Some(ColInFlight {
            out,
            steps: 0,
            no_pause: 0,
        });
    }

    fn pick_free(&mut self, hint: usize) -> Option<usize> {
        let n = self.objects - 1;
        let start = (self.take_cursor - 2 + (hint % n)) % n;
        for off in 0..n {
            let o = 2 + ((start + off) % n);
            if self.free[o] {
                self.take_cursor = 2 + ((o - 2 + 1) % n);
                return Some(o);
            }
        }
        None
    }

    fn step_app(&mut self, app_idx: usize) -> Result<bool, Violation> {
        self.step_app_with_take(app_idx, 0)
    }

    fn step_app_with_take(&mut self, app_idx: usize, take_hint: usize) -> Result<bool, Violation> {
        let Some(mut req) = self.apps[app_idx].in_flight.take() else {
            return Ok(false);
        };

        let fault = self.app_faults[app_idx].fault;
        if fault == Fault::AppSpinOverLimit && self.app_faults[app_idx].counter <= MAX_APP_STEPS {
            self.app_faults[app_idx].counter += 1;
            req.out = "load 0".to_owned();
        }
        if fault == Fault::AppMutateFieldInRest
            && req.kind == AppReqKind::Rest
            && self.app_faults[app_idx].counter == 0
        {
            self.app_faults[app_idx].counter = 1;
            req.out = "put 1 0 1".to_owned();
        }
        if fault == Fault::AppDoublePutInWrite
            && let AppReqKind::Write { obj, field, val } = req.kind
            && req.out == "done"
            && self.app_faults[app_idx].extra_put_target.is_none()
        {
            self.app_faults[app_idx].extra_put_target = Some((obj, field, val));
            req.out = format!("put {obj} {field} {val}");
        }
        if fault == Fault::AppCorruptReadAnswer
            && let AppReqKind::Read { .. } = req.kind
            && req.out.starts_with("done ")
        {
            let answered: usize = req.out[5..].parse().unwrap();
            let bogus = usize::from(answered == 0);
            req.out = format!("done {bogus}");
        }
        if fault == Fault::AppSkipSeqInRead
            && let AppReqKind::Read { .. } = req.kind
            && req.out.starts_with("store ")
        {
            let mut ps = req.out.split(' ');
            let _ = ps.next();
            let w: usize = ps.next().unwrap().parse().unwrap();
            if w >= 16 && (w - 16).is_multiple_of(8) {
                let next_out = self.apps[app_idx].machine.answer("ok");
                req.out = next_out;
            }
        }
        if fault == Fault::AppSkipTakenToggleInNew && req.out.starts_with("store ") {
            let mut ps = req.out.split(' ');
            let _ = ps.next();
            let w: usize = ps.next().unwrap().parse().unwrap();
            let v: u32 = ps.next().unwrap().parse().unwrap();
            if w >= 16 && (w - 16) % 8 == 1 {
                req.out = format!("store {w} {}", v & 0xFFFF);
            }
        }

        let parts: Vec<&str> = req.out.split(' ').collect();
        match parts.as_slice() {
            ["done"] => {
                match req.kind {
                    AppReqKind::Init => {
                        self.apps[app_idx].inited = true;
                    }
                    AppReqKind::Write { .. } => {
                        if req.writes != 1 {
                            return Err(Violation::new(
                                Rule::R3,
                                format!("write executed {} times instead of 1", req.writes),
                            ));
                        }
                    }
                    AppReqKind::Drop { .. } | AppReqKind::Rest => {}
                    AppReqKind::Read { .. } | AppReqKind::New => {
                        return Err(Violation::new(
                            Rule::Protocol,
                            format!("unexpected done without value for {:?}", req.kind),
                        ));
                    }
                }
                return Ok(true);
            }
            ["done", v_str] => {
                let v: usize = v_str.parse().map_err(|_| {
                    Violation::new(Rule::Protocol, format!("bad done value {v_str}"))
                })?;
                match req.kind {
                    AppReqKind::Read { obj, field } => {
                        if v > self.objects {
                            return Err(Violation::new(
                                Rule::Protocol,
                                format!("read returned out-of-range {v}"),
                            ));
                        }
                        if (req.seen_field_vals & (1u32 << v)) == 0 {
                            return Err(Violation::new(
                                Rule::R3,
                                format!(
                                    "read {obj}.{field} answered {v} not in history {:#x}",
                                    req.seen_field_vals
                                ),
                            ));
                        }
                        if v != 0 {
                            match req.saw_read {
                                Some((seen, ep)) => {
                                    if seen == v && (self.free[v] || self.free_epoch[v] != ep) {
                                        return Err(Violation::new(
                                            Rule::R1,
                                            format!(
                                                "read answered {v} which was freed since seen (free={}, ep={} vs {ep})",
                                                self.free[v], self.free_epoch[v]
                                            ),
                                        ));
                                    }
                                }
                                None => {
                                    return Err(Violation::new(
                                        Rule::Protocol,
                                        format!("read answered non-zero {v} without get"),
                                    ));
                                }
                            }
                            self.apps[app_idx].held |= 1u32 << v;
                        }
                    }
                    AppReqKind::New => {
                        if v < 2 || v > self.objects {
                            return Err(Violation::new(
                                Rule::Protocol,
                                format!("new returned invalid {v}"),
                            ));
                        }
                        match req.saw_take {
                            Some((seen, ep)) if seen == v => {
                                if self.free[v] || self.free_epoch[v] != ep {
                                    return Err(Violation::new(
                                        Rule::R1,
                                        format!(
                                            "new answered {v} which was freed since take (free={}, ep={} vs {ep})",
                                            self.free[v], self.free_epoch[v]
                                        ),
                                    ));
                                }
                            }
                            _ => {
                                return Err(Violation::new(
                                    Rule::Protocol,
                                    format!(
                                        "new answered {v} not matching take {:?}",
                                        req.saw_take
                                    ),
                                ));
                            }
                        }
                        self.apps[app_idx].held |= 1u32 << v;
                    }
                    AppReqKind::Init
                    | AppReqKind::Write { .. }
                    | AppReqKind::Drop { .. }
                    | AppReqKind::Rest => {
                        return Err(Violation::new(
                            Rule::Protocol,
                            format!("unexpected done {v} for {:?}", req.kind),
                        ));
                    }
                }
                return Ok(true);
            }
            _ => {}
        }

        req.steps += 1;
        if req.steps > MAX_APP_STEPS {
            return Err(Violation::new(
                Rule::R4,
                format!(
                    "app {app_idx} exceeded {MAX_APP_STEPS} steps on {:?} (last out: {})",
                    req.kind, req.out
                ),
            ));
        }

        let reply = match parts.as_slice() {
            ["load", w_s] => {
                let w: usize = w_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(Rule::Protocol, format!("bad load word {w}")));
                }
                self.words[w].to_string()
            }
            ["store", w_s, v_s] => {
                let w: usize = w_s.parse().unwrap();
                let v: u32 = v_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(
                        Rule::Protocol,
                        format!("bad store word {w}"),
                    ));
                }
                self.words[w] = v;
                "ok".to_owned()
            }
            ["cas", w_s, old_s, new_s] => {
                let w: usize = w_s.parse().unwrap();
                let old: u32 = old_s.parse().unwrap();
                let new: u32 = new_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(Rule::Protocol, format!("bad cas word {w}")));
                }
                let seen = self.words[w];
                if seen == old {
                    self.words[w] = new;
                }
                seen.to_string()
            }
            ["add", w_s, d_s] => {
                let w: usize = w_s.parse().unwrap();
                let d: u32 = d_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(Rule::Protocol, format!("bad add word {w}")));
                }
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(d);
                seen.to_string()
            }
            ["get", o_s, f_s] => {
                let o: usize = o_s.parse().unwrap();
                let f: usize = f_s.parse().unwrap();
                if o < 1 || o > self.objects || f > 1 {
                    return Err(Violation::new(Rule::Protocol, format!("bad get {o}.{f}")));
                }
                let v = self.fields[o][f];
                if v != 0 && matches!(req.kind, AppReqKind::Read { .. }) {
                    req.saw_read = Some((v, self.free_epoch[v]));
                }
                v.to_string()
            }
            ["put", o_s, f_s, v_s] => {
                let o: usize = o_s.parse().unwrap();
                let f: usize = f_s.parse().unwrap();
                let v: usize = v_s.parse().unwrap();
                if o < 1 || o > self.objects || f > 1 || v > self.objects {
                    return Err(Violation::new(
                        Rule::Protocol,
                        format!("bad put {o}.{f}={v}"),
                    ));
                }
                match req.kind {
                    AppReqKind::Write { obj, field, val } => {
                        if o != obj || f != field || v != val {
                            return Err(Violation::new(
                                Rule::R3,
                                format!("write mutated {o}.{f}={v} instead of {obj}.{field}={val}"),
                            ));
                        }
                        req.writes += 1;
                        if req.writes > 1 {
                            return Err(Violation::new(
                                Rule::R3,
                                format!("write {obj}.{field}={val} wrote more than once"),
                            ));
                        }
                    }
                    AppReqKind::Init
                    | AppReqKind::Read { .. }
                    | AppReqKind::New
                    | AppReqKind::Drop { .. }
                    | AppReqKind::Rest => {
                        return Err(Violation::new(
                            Rule::R3,
                            format!("put {o}.{f}={v} during non-write {:?}", req.kind),
                        ));
                    }
                }
                self.fields[o][f] = v;
                self.record_field_change(o, f, v);
                "ok".to_owned()
            }
            ["swap", o_s, f_s, old_s, new_s] => {
                let o: usize = o_s.parse().unwrap();
                let f: usize = f_s.parse().unwrap();
                let old: usize = old_s.parse().unwrap();
                let new: usize = new_s.parse().unwrap();
                if o < 1 || o > self.objects || f > 1 || new > self.objects {
                    return Err(Violation::new(
                        Rule::Protocol,
                        format!("bad swap {o}.{f} {old}->{new}"),
                    ));
                }
                let seen = self.fields[o][f];
                if seen == old {
                    match req.kind {
                        AppReqKind::Write { obj, field, val } => {
                            if o != obj || f != field || new != val {
                                return Err(Violation::new(
                                    Rule::R3,
                                    format!(
                                        "swap mutated {o}.{f}={new} instead of {obj}.{field}={val}"
                                    ),
                                ));
                            }
                            req.writes += 1;
                            if req.writes > 1 {
                                return Err(Violation::new(
                                    Rule::R3,
                                    format!("write {obj}.{field}={val} swapped more than once"),
                                ));
                            }
                        }
                        AppReqKind::Init
                        | AppReqKind::Read { .. }
                        | AppReqKind::New
                        | AppReqKind::Drop { .. }
                        | AppReqKind::Rest => {
                            return Err(Violation::new(
                                Rule::R3,
                                format!("swap {o}.{f}={new} during non-write {:?}", req.kind),
                            ));
                        }
                    }
                    self.fields[o][f] = new;
                    self.record_field_change(o, f, new);
                }
                seen.to_string()
            }
            ["take"] => {
                if req.kind != AppReqKind::New {
                    return Err(Violation::new(
                        Rule::Protocol,
                        format!("take during {:?}", req.kind),
                    ));
                }
                let o = self
                    .pick_free(take_hint)
                    .ok_or_else(|| Violation::new(Rule::Protocol, "no free object for take"))?;
                self.free[o] = false;
                self.fields[o] = [0, 0];
                req.saw_take = Some((o, self.free_epoch[o]));
                o.to_string()
            }
            other => {
                return Err(Violation::new(
                    Rule::Protocol,
                    format!("app emitted illegal op: {other:?}"),
                ));
            }
        };

        if fault == Fault::AppDoublePutInWrite
            && self.app_faults[app_idx].extra_put_target.is_some()
        {
            req.out = "done".to_owned();
        } else {
            req.out = self.apps[app_idx].machine.answer(&reply);
        }
        self.apps[app_idx].in_flight = Some(req);
        Ok(true)
    }

    fn step_collector(&mut self) -> Result<(bool, bool), Violation> {
        let Some(mut req) = self.collector.in_flight.take() else {
            return Ok((false, false));
        };

        let fault = self.col_fault.fault;
        if fault == Fault::CollectorPauseOverLimit && self.col_fault.counter <= MAX_COLLECT_STEPS {
            self.col_fault.counter += 1;
            req.out = "pause".to_owned();
        }
        if fault == Fault::CollectorNoPauseOverLimit
            && self.col_fault.counter <= MAX_COLLECT_NO_PAUSE
        {
            self.col_fault.counter += 1;
            req.out = "load 0".to_owned();
        }
        if fault == Fault::CollectorSkipFree && req.out.starts_with("free ") {
            let next_out = self.collector.machine.answer("ok");
            req.out = next_out;
        }
        if fault == Fault::CollectorDoubleFree && req.out == "done" && self.collector.inited {
            req.out = "free 2".to_owned();
        }
        if fault == Fault::CollectorSkipHeldLoad && req.out.starts_with("load ") {
            let w: usize = req.out[5..].parse().unwrap();
            if w >= 16 && (w - 16) % 8 == 1 && self.words[w] & 0xFFFF != 0 {
                self.col_fault.skip_next_held_is_zero = true;
            }
        }
        if fault == Fault::CollectorSkipShadeLoad && req.out.starts_with("load ") {
            let w: usize = req.out[5..].parse().unwrap();
            if w >= 16 && (w - 16) % 8 == 2 {
                self.col_fault.skip_next_held_is_zero = true;
            }
        }

        let parts: Vec<&str> = req.out.split(' ').collect();
        if parts.as_slice() == ["done"] {
            if self.collector.inited {
                self.collector.completed_collects += 1;
                if req.steps > self.collector.max_steps {
                    self.collector.max_steps = req.steps;
                }
                if req.no_pause > self.collector.max_no_pause {
                    self.collector.max_no_pause = req.no_pause;
                }
                if let Some((prev_g, prev_epochs)) = self.collector.prev_garbage {
                    for o in 1..=self.objects {
                        if (prev_g & (1u32 << o)) != 0
                            && !self.free[o]
                            && self.free_epoch[o] == prev_epochs[o]
                        {
                            return Err(Violation::new(
                                Rule::R2,
                                format!(
                                    "object {o} was garbage when collect #{} started, never freed by end of collect #{}",
                                    self.collector.completed_collects - 1,
                                    self.collector.completed_collects
                                ),
                            ));
                        }
                    }
                }
                self.collector.prev_garbage = self.collector.cur_garbage.take();
            } else {
                self.collector.inited = true;
            }
            return Ok((true, false));
        }

        req.steps += 1;
        req.no_pause += 1;
        let is_pause = parts.as_slice() == ["pause"];
        if is_pause {
            req.no_pause = 0;
        }
        if req.steps > self.collector.max_steps {
            self.collector.max_steps = req.steps;
        }
        if req.no_pause > self.collector.max_no_pause {
            self.collector.max_no_pause = req.no_pause;
        }
        if req.steps > MAX_COLLECT_STEPS {
            return Err(Violation::new(
                Rule::R5,
                format!("collect exceeded {MAX_COLLECT_STEPS} steps"),
            ));
        }
        if req.no_pause > MAX_COLLECT_NO_PAUSE {
            return Err(Violation::new(
                Rule::R5,
                format!("collect exceeded {MAX_COLLECT_NO_PAUSE} steps without pause"),
            ));
        }

        let reply = match parts.as_slice() {
            ["load", w_s] => {
                let w: usize = w_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(Rule::Protocol, format!("bad load word {w}")));
                }
                let mut val = self.words[w];
                if self.col_fault.skip_next_held_is_zero {
                    self.col_fault.skip_next_held_is_zero = false;
                    if fault == Fault::CollectorSkipHeldLoad {
                        val &= 0xFFFF_0000;
                    } else {
                        val = 0;
                    }
                }
                val.to_string()
            }
            ["store", w_s, v_s] => {
                let w: usize = w_s.parse().unwrap();
                let v: u32 = v_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(
                        Rule::Protocol,
                        format!("bad store word {w}"),
                    ));
                }
                self.words[w] = v;
                "ok".to_owned()
            }
            ["cas", w_s, old_s, new_s] => {
                let w: usize = w_s.parse().unwrap();
                let old: u32 = old_s.parse().unwrap();
                let new: u32 = new_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(Rule::Protocol, format!("bad cas word {w}")));
                }
                let seen = self.words[w];
                if seen == old {
                    self.words[w] = new;
                }
                seen.to_string()
            }
            ["add", w_s, d_s] => {
                let w: usize = w_s.parse().unwrap();
                let d: u32 = d_s.parse().unwrap();
                if w >= NUM_WORDS {
                    return Err(Violation::new(Rule::Protocol, format!("bad add word {w}")));
                }
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(d);
                seen.to_string()
            }
            ["get", o_s, f_s] => {
                let o: usize = o_s.parse().unwrap();
                let f: usize = f_s.parse().unwrap();
                if o < 1 || o > self.objects || f > 1 {
                    return Err(Violation::new(Rule::Protocol, format!("bad get {o}.{f}")));
                }
                self.fields[o][f].to_string()
            }
            ["free", o_s] => {
                let o: usize = o_s.parse().unwrap();
                if o < 1 || o > self.objects {
                    return Err(Violation::new(Rule::Protocol, format!("bad free {o}")));
                }
                if self.free[o] {
                    return Err(Violation::new(
                        Rule::R1,
                        format!("collector freed already-free object {o}"),
                    ));
                }
                let live = self.live_mask();
                if (live & (1u32 << o)) != 0 {
                    return Err(Violation::new(
                        Rule::R1,
                        format!("collector freed live object {o}"),
                    ));
                }
                let protected = self.protected_mask();
                if (protected & (1u32 << o)) != 0 {
                    return Err(Violation::new(
                        Rule::R1,
                        format!("collector freed object {o} protected by unfinished request"),
                    ));
                }
                self.free[o] = true;
                self.free_epoch[o] += 1;
                for f in 0..2 {
                    self.fields[o][f] = 0;
                    self.record_field_change(o, f, 0);
                }
                "ok".to_owned()
            }
            ["pause"] => "ok".to_owned(),
            ["put" | "swap", ..] => {
                return Err(Violation::new(
                    Rule::R3,
                    format!("collector mutated field: {parts:?}"),
                ));
            }
            other => {
                return Err(Violation::new(
                    Rule::Protocol,
                    format!("collector emitted illegal op: {other:?}"),
                ));
            }
        };

        req.out = self.collector.machine.answer(&reply);
        self.collector.in_flight = Some(req);
        Ok((true, is_pause))
    }

    fn finish_app(&mut self, app_idx: usize) -> Result<(), Violation> {
        while self.apps[app_idx].in_flight.is_some() {
            self.step_app(app_idx)?;
        }
        Ok(())
    }

    fn run_app_req(&mut self, app_idx: usize, kind: AppReqKind) -> Result<(), Violation> {
        self.start_app_req(app_idx, kind);
        self.finish_app(app_idx)
    }

    fn set_fault(&mut self, fault: Fault) {
        self.col_fault.fault = fault;
        for af in &mut self.app_faults {
            af.fault = fault;
        }
    }

    fn run_collect_with_turns(&mut self) -> Result<(), Violation> {
        self.start_collect();
        while self.collector.in_flight.is_some() {
            let (_, paused) = self.step_collector()?;
            if paused {
                for i in 0..self.apps_count {
                    if self.apps[i].in_flight.is_some() {
                        self.step_app(i)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum ScheduleAction {
    StepApp { app_idx: u8, op_seed: u8 },
    StepCollector,
    BurstApp { app_idx: u8, steps: u8 },
    FreezeUntilPause { max_col_steps: u8 },
    CollectRoundRobin,
}

fn choose_app_req(world: &World, app_idx: usize, seed: u8) -> AppReqKind {
    let held = world.held_objects(app_idx);
    let non_root: Vec<usize> = held.iter().copied().filter(|&o| o != 1).collect();
    let can_alloc = held.len() < MAX_HELD && world.free_count() > world.in_flight_new_count() + 1;
    let idx = usize::from(seed);
    let choice = seed % 5;
    match choice {
        0 => {
            if can_alloc {
                AppReqKind::New
            } else if non_root.is_empty() {
                AppReqKind::Rest
            } else {
                AppReqKind::Drop {
                    obj: non_root[idx % non_root.len()],
                }
            }
        }
        1 => {
            if held.len() < MAX_HELD {
                let obj = held[idx % held.len()];
                let field = usize::from((seed >> 3) & 1);
                AppReqKind::Read { obj, field }
            } else {
                AppReqKind::Drop {
                    obj: non_root[idx % non_root.len()],
                }
            }
        }
        2 => {
            let obj = held[idx % held.len()];
            let field = usize::from((seed >> 3) & 1);
            let val = if (seed >> 4).trailing_zeros() >= 2 {
                0
            } else {
                held[usize::from(seed >> 1) % held.len()]
            };
            AppReqKind::Write { obj, field, val }
        }
        3 => {
            if non_root.is_empty() {
                AppReqKind::Rest
            } else {
                AppReqKind::Drop {
                    obj: non_root[idx % non_root.len()],
                }
            }
        }
        _ => AppReqKind::Rest,
    }
}

fn run_schedule(
    apps_count: usize,
    objects: usize,
    actions: &[ScheduleAction],
) -> Result<World, Violation> {
    let mut world = World::new(apps_count, objects);
    world.init_all()?;

    for &action in actions {
        match action {
            ScheduleAction::StepApp { app_idx, op_seed } => {
                let i = usize::from(app_idx) % world.apps_count;
                if world.apps[i].in_flight.is_none() {
                    let req = choose_app_req(&world, i, op_seed);
                    world.start_app_req(i, req);
                }
                world.step_app_with_take(i, usize::from(op_seed))?;
            }
            ScheduleAction::StepCollector => {
                if world.collector.in_flight.is_none() {
                    world.start_collect();
                }
                world.step_collector()?;
            }
            ScheduleAction::BurstApp { app_idx, steps } => {
                let i = usize::from(app_idx) % world.apps_count;
                for s in 0..=steps {
                    if world.apps[i].in_flight.is_none() {
                        let req = choose_app_req(&world, i, app_idx.wrapping_add(s * 7));
                        world.start_app_req(i, req);
                    }
                    world.step_app_with_take(i, usize::from(s))?;
                }
            }
            ScheduleAction::FreezeUntilPause { max_col_steps } => {
                if world.collector.in_flight.is_none() {
                    world.start_collect();
                }
                for _ in 0..=max_col_steps {
                    let (progressed, paused) = world.step_collector()?;
                    if !progressed || paused || world.collector.in_flight.is_none() {
                        break;
                    }
                }
            }
            ScheduleAction::CollectRoundRobin => {
                if world.collector.in_flight.is_none() {
                    world.start_collect();
                }
                let mut guard = 0usize;
                while world.collector.in_flight.is_some() {
                    world.step_collector()?;
                    for i in 0..world.apps_count {
                        if world.apps[i].in_flight.is_some() {
                            world.step_app(i)?;
                        }
                    }
                    guard += 1;
                    assert!(guard <= MAX_COLLECT_STEPS + 10);
                }
            }
        }
    }

    for i in 0..world.apps_count {
        world.finish_app(i)?;
    }
    if world.collector.in_flight.is_some() {
        while world.collector.in_flight.is_some() {
            world.step_collector()?;
        }
    }
    world.run_collect_with_turns()?;
    world.run_collect_with_turns()?;
    Ok(world)
}

fn run_busy_apps_collect(
    apps_count: usize,
    objects: usize,
    seeds: &[u8],
    one_app_per_pause: bool,
) -> Result<(), Violation> {
    let mut world = World::new(apps_count, objects);
    world.init_all()?;

    let mut cursor = 0usize;
    let mut round = 0usize;
    for _ in 0..5 {
        world.start_collect();
        while world.collector.in_flight.is_some() {
            let (_, paused) = world.step_collector()?;
            if paused {
                if one_app_per_pause {
                    let i = round % world.apps_count;
                    round += 1;
                    if world.apps[i].in_flight.is_none() {
                        let seed = seeds.get(cursor % seeds.len().max(1)).copied().unwrap_or(0);
                        cursor += 1;
                        let req = choose_app_req(&world, i, seed);
                        world.start_app_req(i, req);
                    }
                    world.step_app_with_take(i, cursor)?;
                } else {
                    for i in 0..world.apps_count {
                        if world.apps[i].in_flight.is_none() {
                            let seed = seeds.get(cursor % seeds.len().max(1)).copied().unwrap_or(0);
                            cursor += 1;
                            let req = choose_app_req(&world, i, seed);
                            world.start_app_req(i, req);
                        }
                        world.step_app_with_take(i, cursor)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn schedule_strategy() -> impl Strategy<Value = (usize, usize, Vec<ScheduleAction>)> {
    let action = prop_oneof![
        4 => (any::<u8>(), any::<u8>()).prop_map(|(app_idx, op_seed)| {
            ScheduleAction::StepApp { app_idx, op_seed }
        }),
        3 => Just(ScheduleAction::StepCollector),
        1 => (any::<u8>(), 1u8..12).prop_map(|(app_idx, steps)| {
            ScheduleAction::BurstApp { app_idx, steps }
        }),
        1 => (1u8..20).prop_map(|max_col_steps| ScheduleAction::FreezeUntilPause { max_col_steps }),
        1 => Just(ScheduleAction::CollectRoundRobin),
    ];
    (
        1usize..=4,
        4usize..=16,
        prop::collection::vec(action, 0..160),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_adversarial_schedules_hold_all_rules((apps, objects, actions) in schedule_strategy()) {
        let res = run_schedule(apps, objects, &actions);
        prop_assert!(res.is_ok(), "violation: {:?}", res.err());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn busy_apps_never_starve_collections(
        apps in 1usize..=4,
        objects in 4usize..=16,
        one_app_per_pause in any::<bool>(),
        seeds in prop::collection::vec(any::<u8>(), 1..64),
    ) {
        let res = run_busy_apps_collect(apps, objects, &seeds, one_app_per_pause);
        prop_assert!(res.is_ok(), "violation: {:?}", res.err());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn garbage_is_freed_within_two_collections(
        apps in 1usize..=4,
        objects in 6usize..=16,
        ops in prop::collection::vec((0u8..4, any::<u8>()), 1..60),
    ) {
        let mut world = World::new(apps, objects);
        world.init_all().unwrap();

        for (app_raw, seed) in ops {
            let i = usize::from(app_raw) % apps;
            let req = choose_app_req(&world, i, seed);
            world.run_app_req(i, req).unwrap();
            if seed % 9 == 0 {
                let res = world.run_collect_with_turns();
                prop_assert!(res.is_ok(), "violation: {:?}", res.err());
            }
        }
        let g = world.garbage_mask();
        world.run_collect_with_turns().unwrap();
        world.run_collect_with_turns().unwrap();
        for (o, &is_free) in world.free.iter().enumerate().take(objects + 1).skip(1) {
            if (g & (1u32 << o)) != 0 {
                prop_assert!(is_free, "garbage object {o} not freed after 2 collects");
            }
        }
    }
}

#[test]
fn read_seen_then_overwritten_and_dropped_during_collect() {
    let mut w = World::new(2, 6);
    w.init_all().unwrap();

    w.run_app_req(0, AppReqKind::New).unwrap();
    let x = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: x,
        },
    )
    .unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();

    w.start_app_req(1, AppReqKind::Read { obj: 1, field: 0 });
    w.step_app(1).unwrap();
    w.step_app(1).unwrap();
    assert_eq!(
        w.apps[1]
            .in_flight
            .as_ref()
            .unwrap()
            .saw_read
            .map(|(o, _)| o),
        Some(x)
    );

    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: 0,
        },
    )
    .unwrap();

    w.start_collect();
    for _ in 0..40 {
        if w.collector.in_flight.is_none() {
            break;
        }
        w.step_collector().unwrap();
    }
    assert!(
        !w.free[x],
        "collector freed object {x} seen by unfinished read"
    );

    w.finish_app(1).unwrap();
    while w.collector.in_flight.is_some() {
        let (_, paused) = w.step_collector().unwrap();
        if paused {
            for i in 0..w.apps_count {
                if w.apps[i].in_flight.is_some() {
                    w.step_app(i).unwrap();
                }
            }
        }
    }
    assert!(!w.free[x], "collector freed object {x} now held by app 1");

    w.run_app_req(1, AppReqKind::Drop { obj: x }).unwrap();
    w.run_collect_with_turns().unwrap();
    w.run_collect_with_turns().unwrap();
    assert!(w.free[x], "garbage object {x} should be freed");
}

#[test]
fn new_paused_after_take_before_publishing_held() {
    let mut w = World::new(2, 6);
    w.init_all().unwrap();

    w.start_app_req(0, AppReqKind::New);
    w.step_app(0).unwrap();
    w.step_app(0).unwrap();
    let x = w.apps[0].in_flight.as_ref().unwrap().saw_take.unwrap().0;
    assert!(!w.free[x]);

    w.run_collect_with_turns().unwrap();
    w.run_collect_with_turns().unwrap();
    assert!(!w.free[x], "collector freed newly taken object {x}");
    w.finish_app(0).unwrap();
    assert_eq!(w.held_objects(0), vec![1, x]);

    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();
    w.run_collect_with_turns().unwrap();
    w.run_collect_with_turns().unwrap();
    assert!(w.free[x], "dropped object {x} should be freed");
}

#[test]
fn tricolor_write_paused_after_loading_idle_gc_state() {
    let mut w = World::new(2, 6);
    w.init_all().unwrap();

    w.run_app_req(0, AppReqKind::New).unwrap();
    let x = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();

    w.start_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: x,
        },
    );
    w.step_app(0).unwrap();
    w.step_app(0).unwrap();
    assert!(
        w.apps[0]
            .in_flight
            .as_ref()
            .unwrap()
            .out
            .starts_with("put ")
    );

    w.start_collect();
    for _ in 0..30 {
        if w.collector.in_flight.is_none() {
            break;
        }
        w.step_collector().unwrap();
    }

    w.finish_app(0).unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();

    while w.collector.in_flight.is_some() {
        let (_, paused) = w.step_collector().unwrap();
        if paused {
            for i in 0..w.apps_count {
                if w.apps[i].in_flight.is_some() {
                    w.step_app(i).unwrap();
                }
            }
        }
    }
    assert!(!w.free[x], "object {x} reachable from 1.0 must survive");

    w.run_collect_with_turns().unwrap();
    assert!(!w.free[x]);
}

#[test]
fn relay_across_apps_during_mark_phase() {
    let mut w = World::new(3, 8);
    w.init_all().unwrap();

    w.run_app_req(0, AppReqKind::New).unwrap();
    let b = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(0, AppReqKind::New).unwrap();
    let c = w
        .held_objects(0)
        .into_iter()
        .find(|&o| o != 1 && o != b)
        .unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: b,
            field: 0,
            val: c,
        },
    )
    .unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: c }).unwrap();

    w.start_collect();
    for _ in 0..10 {
        w.step_collector().unwrap();
    }

    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: b,
        },
    )
    .unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: b }).unwrap();

    w.run_app_req(1, AppReqKind::Read { obj: 1, field: 0 })
        .unwrap();
    w.run_app_req(1, AppReqKind::Read { obj: b, field: 0 })
        .unwrap();
    w.run_app_req(
        1,
        AppReqKind::Write {
            obj: b,
            field: 0,
            val: 0,
        },
    )
    .unwrap();
    w.run_app_req(1, AppReqKind::Drop { obj: b }).unwrap();

    while w.collector.in_flight.is_some() {
        let (_, paused) = w.step_collector().unwrap();
        if paused {
            for i in 0..w.apps_count {
                if w.apps[i].in_flight.is_some() {
                    w.step_app(i).unwrap();
                }
            }
        }
    }

    assert!(!w.free[c], "live relayed object {c} must survive");
    assert!(w.held_objects(1).contains(&c));

    w.run_collect_with_turns().unwrap();
    assert!(!w.free[c]);
}

#[test]
fn garbage_cycle_is_freed() {
    let mut w = World::new(1, 6);
    w.init_all().unwrap();

    w.run_app_req(0, AppReqKind::New).unwrap();
    let a = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(0, AppReqKind::New).unwrap();
    let b = w
        .held_objects(0)
        .into_iter()
        .find(|&o| o != 1 && o != a)
        .unwrap();

    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: a,
            field: 0,
            val: b,
        },
    )
    .unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: b,
            field: 1,
            val: a,
        },
    )
    .unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: a }).unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: b }).unwrap();

    w.run_collect_with_turns().unwrap();
    w.run_collect_with_turns().unwrap();
    assert!(w.free[a] && w.free[b], "garbage cycle should be freed");
}

#[test]
fn arbitrary_app_ids_and_delayed_app_init() {
    let mut w = World::with_ids_and_fault(2, 8, &[7, 42], Fault::None);
    w.start_collector_init();
    while w.collector.in_flight.is_some() {
        w.step_collector().unwrap();
    }
    w.start_app_init(0);
    while w.apps[0].in_flight.is_some() {
        w.step_app(0).unwrap();
    }
    w.run_app_req(0, AppReqKind::New).unwrap();
    let a = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_collect_with_turns().unwrap();
    assert!(!w.free[a]);

    w.start_app_init(1);
    while w.apps[1].in_flight.is_some() {
        w.step_app(1).unwrap();
    }
    w.run_app_req(1, AppReqKind::New).unwrap();
    let b = w.held_objects(1).into_iter().find(|&o| o != 1).unwrap();
    assert_ne!(a, b);
    w.run_collect_with_turns().unwrap();
    assert!(!w.free[a] && !w.free[b]);
}

#[test]
fn read_write_root_and_double_read_single_drop() {
    let mut w = World::new(2, 6);
    w.init_all().unwrap();

    w.run_app_req(0, AppReqKind::New).unwrap();
    let x = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: x,
        },
    )
    .unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 1,
            val: 1,
        },
    )
    .unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();

    w.run_app_req(1, AppReqKind::Read { obj: 1, field: 0 })
        .unwrap();
    w.run_app_req(1, AppReqKind::Read { obj: 1, field: 0 })
        .unwrap();
    w.run_app_req(1, AppReqKind::Read { obj: 1, field: 1 })
        .unwrap();
    w.run_app_req(1, AppReqKind::Drop { obj: 1 }).unwrap();
    assert!(w.held_objects(1).contains(&1));
    assert!(w.held_objects(1).contains(&x));

    w.run_app_req(1, AppReqKind::Drop { obj: x }).unwrap();
    assert!(!w.held_objects(1).contains(&x));
    w.run_collect_with_turns().unwrap();
    assert!(!w.free[x], "x still reachable from 1.0");

    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: 0,
        },
    )
    .unwrap();
    w.run_collect_with_turns().unwrap();
    w.run_collect_with_turns().unwrap();
    assert!(w.free[x]);
}

#[test]
fn check_catches_r1_free_live_when_held_load_skipped() {
    let mut w = World::with_fault(1, 6, Fault::CollectorSkipHeldLoad);
    w.init_all().unwrap();
    w.run_app_req(0, AppReqKind::New).unwrap();
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R1);
}

fn run_tricolor_move_during_collect(fault: Fault) -> Result<usize, Violation> {
    let mut w = World::with_fault(1, 6, fault);
    w.init_all()?;

    w.run_app_req(0, AppReqKind::New)?;
    let y = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(0, AppReqKind::New)?;
    let x = w
        .held_objects(0)
        .into_iter()
        .find(|&o| o != 1 && o != y)
        .unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: y,
        },
    )?;
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: y,
            field: 0,
            val: x,
        },
    )?;
    w.run_app_req(0, AppReqKind::Drop { obj: x })?;
    w.run_app_req(0, AppReqKind::Drop { obj: y })?;

    let target_get = format!("get {y} 0");
    w.start_collect();
    let mut moved = false;
    while w.collector.in_flight.is_some() {
        if !moved
            && w.collector
                .in_flight
                .as_ref()
                .is_some_and(|c| c.out == target_get)
        {
            moved = true;
            w.run_app_req(0, AppReqKind::Read { obj: 1, field: 0 })?;
            w.run_app_req(0, AppReqKind::Read { obj: y, field: 0 })?;
            w.run_app_req(
                0,
                AppReqKind::Write {
                    obj: y,
                    field: 0,
                    val: 0,
                },
            )?;
            w.run_app_req(
                0,
                AppReqKind::Write {
                    obj: 1,
                    field: 0,
                    val: x,
                },
            )?;
            w.run_app_req(0, AppReqKind::Drop { obj: y })?;
            w.run_app_req(0, AppReqKind::Drop { obj: x })?;
        }
        w.step_collector()?;
    }
    assert!(moved, "collector never reached {target_get}");
    Ok(x)
}

#[test]
fn tricolor_move_from_gray_to_black_survives() {
    let _x = run_tricolor_move_during_collect(Fault::None).unwrap();
}

#[test]
fn check_catches_r1_free_live_when_shade_load_skipped() {
    let res = run_tricolor_move_during_collect(Fault::CollectorSkipShadeLoad);
    assert_eq!(res.unwrap_err().rule, Rule::R1);
}

#[test]
fn check_catches_r1_free_already_free_object() {
    let mut w = World::with_fault(1, 6, Fault::CollectorDoubleFree);
    w.init_all().unwrap();
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R1);
}

#[test]
fn check_catches_r1_freed_since_read_saw_it() {
    let mut w = World::with_fault(2, 6, Fault::AppSkipSeqInRead);
    w.init_all().unwrap();
    w.run_app_req(0, AppReqKind::New).unwrap();
    let x = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: x,
        },
    )
    .unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();

    w.start_app_req(1, AppReqKind::Read { obj: 1, field: 0 });
    w.step_app(1).unwrap();
    assert_eq!(
        w.apps[1]
            .in_flight
            .as_ref()
            .unwrap()
            .saw_read
            .map(|(o, _)| o),
        Some(x)
    );

    w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: 0,
        },
    )
    .unwrap();
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R1);
}

#[test]
fn check_catches_r2_when_collector_skips_free() {
    let mut w = World::with_fault(1, 6, Fault::CollectorSkipFree);
    w.init_all().unwrap();
    w.run_app_req(0, AppReqKind::New).unwrap();
    let x = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();
    w.run_collect_with_turns().unwrap();
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R2);
}

#[test]
fn check_catches_r2_when_app_skips_taken_toggle() {
    let mut w = World::with_fault(1, 6, Fault::AppSkipTakenToggleInNew);
    w.init_all().unwrap();
    w.run_app_req(0, AppReqKind::New).unwrap();
    let x = w.held_objects(0).into_iter().find(|&o| o != 1).unwrap();
    w.run_app_req(0, AppReqKind::Drop { obj: x }).unwrap();
    w.run_collect_with_turns().unwrap();
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R2);
}

#[test]
fn check_catches_r3_corrupt_read_answer() {
    let mut w = World::with_fault(1, 6, Fault::AppCorruptReadAnswer);
    w.init_all().unwrap();
    let res = w.run_app_req(0, AppReqKind::Read { obj: 1, field: 0 });
    assert_eq!(res.unwrap_err().rule, Rule::R3);
}

#[test]
fn check_catches_r3_double_put_in_write() {
    let mut w = World::with_fault(1, 6, Fault::AppDoublePutInWrite);
    w.init_all().unwrap();
    let res = w.run_app_req(
        0,
        AppReqKind::Write {
            obj: 1,
            field: 0,
            val: 1,
        },
    );
    assert_eq!(res.unwrap_err().rule, Rule::R3);
}

#[test]
fn check_catches_r3_mutate_field_in_rest() {
    let mut w = World::with_fault(1, 6, Fault::AppMutateFieldInRest);
    w.init_all().unwrap();
    let res = w.run_app_req(0, AppReqKind::Rest);
    assert_eq!(res.unwrap_err().rule, Rule::R3);
}

#[test]
fn check_catches_r4_app_exceeds_step_limit() {
    let mut w = World::new(1, 6);
    w.init_all().unwrap();
    w.set_fault(Fault::AppSpinOverLimit);
    let res = w.run_app_req(0, AppReqKind::Rest);
    assert_eq!(res.unwrap_err().rule, Rule::R4);
}

#[test]
fn check_catches_r5_collect_exceeds_step_limit() {
    let mut w = World::new(1, 6);
    w.init_all().unwrap();
    w.set_fault(Fault::CollectorPauseOverLimit);
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R5);
}

#[test]
fn check_catches_r5_collect_exceeds_no_pause_limit() {
    let mut w = World::new(1, 6);
    w.init_all().unwrap();
    w.set_fault(Fault::CollectorNoPauseOverLimit);
    let res = w.run_collect_with_turns();
    assert_eq!(res.unwrap_err().rule, Rule::R5);
}

#[test]
fn concurrent_app_init_with_collector_running() {
    let mut w = World::with_ids_and_fault(4, 16, &[99, 100, 3, 4], Fault::None);
    w.start_collector_init();
    while w.collector.in_flight.is_some() {
        w.step_collector().unwrap();
    }
    for i in 0..4 {
        w.start_app_init(i);
    }
    w.start_collect();
    for _ in 0..4 {
        for i in 0..4 {
            w.step_app(i).unwrap();
        }
        if w.collector.in_flight.is_some() {
            w.step_collector().unwrap();
        }
    }
    for i in 0..4 {
        w.finish_app(i).unwrap();
        w.run_app_req(i, AppReqKind::New).unwrap();
    }
    while w.collector.in_flight.is_some() {
        w.step_collector().unwrap();
    }
    w.run_collect_with_turns().unwrap();
    assert_eq!(w.free_count(), 11);
}

#[test]
fn worst_case_r5_trickle_handshake_4_apps_16_objects() {
    let mut w = World::new(4, 16);
    w.init_all().unwrap();

    for i in 0..3 {
        for _ in 0..4 {
            w.run_app_req(i, AppReqKind::New).unwrap();
        }
    }
    for _ in 0..3 {
        w.run_app_req(3, AppReqKind::New).unwrap();
    }

    let mut held_per_app: Vec<Vec<usize>> = (0..4)
        .map(|i| w.held_objects(i).into_iter().filter(|&o| o != 1).collect())
        .collect();

    let mut pause_turn = 0usize;
    w.start_collect();
    while w.collector.in_flight.is_some() {
        let (_, paused) = w.step_collector().unwrap();
        if paused {
            let i = pause_turn % 4;
            pause_turn += 1;
            if w.apps[i].in_flight.is_none() {
                if let Some(o) = held_per_app[i].pop() {
                    w.start_app_req(
                        i,
                        AppReqKind::Write {
                            obj: 1,
                            field: pause_turn % 2,
                            val: o,
                        },
                    );
                } else {
                    w.start_app_req(
                        i,
                        AppReqKind::Read {
                            obj: 1,
                            field: pause_turn % 2,
                        },
                    );
                }
            }
            w.step_app(i).unwrap();
        }
    }
    assert!(w.collector.max_steps <= MAX_COLLECT_STEPS);
    assert!(w.collector.max_no_pause <= MAX_COLLECT_NO_PAUSE);
}

#[test]
fn tight_4_object_heap_churn() {
    let mut w = World::new(4, 4);
    w.init_all().unwrap();
    for round in 0u8..50 {
        let app = usize::from(round) % 4;
        if w.free_count() >= 2 && w.held_objects(app).len() < MAX_HELD {
            w.run_app_req(app, AppReqKind::New).unwrap();
            let o = w.held_objects(app).into_iter().find(|&x| x != 1).unwrap();
            w.run_app_req(
                app,
                AppReqKind::Write {
                    obj: 1,
                    field: usize::from(round & 1),
                    val: o,
                },
            )
            .unwrap();
            w.run_app_req(app, AppReqKind::Drop { obj: o }).unwrap();
        }
        w.run_collect_with_turns().unwrap();
        if round % 3 == 0 {
            w.run_app_req(
                app,
                AppReqKind::Write {
                    obj: 1,
                    field: usize::from(round & 1),
                    val: 0,
                },
            )
            .unwrap();
            w.run_collect_with_turns().unwrap();
            w.run_collect_with_turns().unwrap();
        }
    }
}

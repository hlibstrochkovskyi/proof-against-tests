use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Copy, Debug)]
enum Op {
    Read {
        app: usize,
        obj_idx: usize,
        field: u32,
    },
    Write {
        app: usize,
        obj_idx: usize,
        field: u32,
        val_idx: usize,
    },
    New {
        app: usize,
    },
    Drop {
        app: usize,
        obj_idx: usize,
    },
    Rest {
        app: usize,
    },
    StepApp {
        app: usize,
    },
    StepCollector,
    StartCollect,
}

#[derive(Clone, Debug)]
enum ActiveReq {
    Idle,
    Read {
        obj: u32,
        field: u32,
        seen_vals: u32,
        seen_obj: Option<(u32, u64)>,
        steps: usize,
    },
    Write {
        obj: u32,
        field: u32,
        val: u32,
        wrote_count: usize,
        steps: usize,
    },
    New {
        taken: Option<(u32, u64)>,
        steps: usize,
    },
    Drop {
        steps: usize,
    },
    Rest {
        steps: usize,
    },
}

struct World {
    apps: usize,
    objects: usize,
    words: Vec<u32>,
    fields: Vec<[u32; 2]>,
    free: Vec<bool>,
    alloc_gen: Vec<u64>,
    held: Vec<u32>,
    machines: Vec<Machine>,
    active: Vec<ActiveReq>,
    collector: Machine,
    collecting: bool,
    col_steps: usize,
    col_since_pause: usize,
    col_count: usize,
    garbage_at_collect_start: Vec<(usize, u32, Vec<u64>)>,
}

fn bit(obj: u32) -> u32 {
    if obj > 0 && obj <= 16 {
        1_u32.wrapping_shl(obj)
    } else {
        0
    }
}

impl World {
    fn new(apps: usize, objects: usize) -> Self {
        let mut fields = vec![[0_u32; 2]; objects + 1];
        let mut free = vec![true; objects + 1];
        let alloc_gen = vec![0_u64; objects + 1];
        if let Some(slot) = free.get_mut(1) {
            *slot = false;
        }
        if let Some(f) = fields.get_mut(1) {
            *f = [0, 0];
        }
        let mut words = vec![0_u32; 128];
        let mut machines = Vec::with_capacity(apps);
        let mut held = vec![bit(1); apps];
        let mut active = vec![ActiveReq::Idle; apps];
        for i in 0..apps {
            let mut m = Machine::new();
            let mut reply = m.answer(&format!("app {i} {apps} {objects}"));
            while reply != "done" {
                let resp = Self::exec_word_op(&mut words, &reply);
                reply = m.answer(&resp);
            }
            machines.push(m);
            if let Some(h) = held.get_mut(i) {
                *h = bit(1);
            }
            if let Some(a) = active.get_mut(i) {
                *a = ActiveReq::Idle;
            }
        }
        let mut collector = Machine::new();
        let _ = collector.answer(&format!("collector {apps} {objects}"));
        Self {
            apps,
            objects,
            words,
            fields,
            free,
            alloc_gen,
            held,
            machines,
            active,
            collector,
            collecting: false,
            col_steps: 0,
            col_since_pause: 0,
            col_count: 0,
            garbage_at_collect_start: Vec::new(),
        }
    }

    fn exec_word_op(words: &mut [u32], op: &str) -> String {
        let mut parts = op.split_whitespace();
        let kind = parts.next().unwrap_or("");
        let w = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        match kind {
            "load" => {
                let v = words.get(w).copied().unwrap_or(0);
                v.to_string()
            }
            "store" => {
                let v = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                if let Some(slot) = words.get_mut(w) {
                    *slot = v;
                }
                "ok".to_owned()
            }
            "cas" => {
                let old = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let new_val = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let seen = words.get(w).copied().unwrap_or(0);
                if seen == old
                    && let Some(slot) = words.get_mut(w)
                {
                    *slot = new_val;
                }
                seen.to_string()
            }
            "add" => {
                let d = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let seen = words.get(w).copied().unwrap_or(0);
                if let Some(slot) = words.get_mut(w) {
                    *slot = seen.wrapping_add(d);
                }
                seen.to_string()
            }
            _ => "ok".to_owned(),
        }
    }

    fn live_mask(&self) -> u32 {
        let mut marked = 0_u32;
        for &h in &self.held {
            marked |= h;
        }
        let mut work = marked;
        while work != 0 {
            let o = work.trailing_zeros();
            work &= !bit(o);
            let oi = usize::try_from(o).unwrap_or(0);
            if let Some(&[f0, f1]) = self.fields.get(oi) {
                if f0 != 0 && (marked & bit(f0)) == 0 {
                    marked |= bit(f0);
                    work |= bit(f0);
                }
                if f1 != 0 && (marked & bit(f1)) == 0 {
                    marked |= bit(f1);
                    work |= bit(f1);
                }
            }
        }
        marked
    }

    fn garbage_mask(&self) -> u32 {
        let mut roots = 0_u32;
        for &h in &self.held {
            roots |= h;
        }
        for req in &self.active {
            match req {
                ActiveReq::Read {
                    seen_obj: Some((o, _)),
                    ..
                }
                | ActiveReq::New {
                    taken: Some((o, _)),
                    ..
                } => roots |= bit(*o),
                ActiveReq::Idle
                | ActiveReq::Read { seen_obj: None, .. }
                | ActiveReq::Write { .. }
                | ActiveReq::New { taken: None, .. }
                | ActiveReq::Drop { .. }
                | ActiveReq::Rest { .. } => {}
            }
        }
        let mut marked = roots;
        let mut work = marked;
        while work != 0 {
            let o = work.trailing_zeros();
            work &= !bit(o);
            let oi = usize::try_from(o).unwrap_or(0);
            if let Some(&[f0, f1]) = self.fields.get(oi) {
                if f0 != 0 && (marked & bit(f0)) == 0 {
                    marked |= bit(f0);
                    work |= bit(f0);
                }
                if f1 != 0 && (marked & bit(f1)) == 0 {
                    marked |= bit(f1);
                    work |= bit(f1);
                }
            }
        }
        let mut garbage = 0_u32;
        for o in 1..=self.objects {
            if self.free.get(o).copied() == Some(false) {
                let ou = u32::try_from(o).unwrap_or(0);
                if (marked & bit(ou)) == 0 {
                    garbage |= bit(ou);
                }
            }
        }
        garbage
    }

    fn held_list(&self, app: usize) -> Vec<u32> {
        let mask = self.held.get(app).copied().unwrap_or(0);
        let mut out = Vec::new();
        for o in 1..=u32::try_from(self.objects).unwrap_or(0) {
            if (mask & bit(o)) != 0 {
                out.push(o);
            }
        }
        out
    }

    fn held_count(&self, app: usize) -> usize {
        usize::try_from(self.held.get(app).copied().unwrap_or(0).count_ones()).unwrap_or(0)
    }

    fn has_free(&self) -> bool {
        for o in 2..=self.objects {
            if self.free.get(o).copied() == Some(true) {
                return true;
            }
        }
        false
    }

    fn start_app_req(&mut self, op: Op) -> Result<(), String> {
        match op {
            Op::Read {
                app,
                obj_idx,
                field,
            } => {
                let a = app % self.apps;
                if !matches!(self.active.get(a), Some(ActiveReq::Idle)) {
                    return Ok(());
                }
                if self.held_count(a) >= 6 {
                    return Ok(());
                }
                let list = self.held_list(a);
                let Some(&obj) = list.get(obj_idx % list.len().max(1)) else {
                    return Ok(());
                };
                let f = field % 2;
                let oi = usize::try_from(obj).unwrap_or(0);
                let fi = usize::try_from(f).unwrap_or(0);
                let cur_val = self
                    .fields
                    .get(oi)
                    .and_then(|arr| arr.get(fi))
                    .copied()
                    .unwrap_or(0);
                let cmd = format!("read {obj} {f}");
                if let Some(m) = self.machines.get_mut(a) {
                    let reply = m.answer(&cmd);
                    if let Some(slot) = self.active.get_mut(a) {
                        *slot = ActiveReq::Read {
                            obj,
                            field: f,
                            seen_vals: if cur_val == 0 { 1_u32 } else { bit(cur_val) },
                            seen_obj: None,
                            steps: 1,
                        };
                    }
                    self.process_app_op(a, &reply)?;
                }
            }
            Op::Write {
                app,
                obj_idx,
                field,
                val_idx,
            } => {
                let a = app % self.apps;
                if !matches!(self.active.get(a), Some(ActiveReq::Idle)) {
                    return Ok(());
                }
                let list = self.held_list(a);
                let Some(&obj) = list.get(obj_idx % list.len().max(1)) else {
                    return Ok(());
                };
                let val = if val_idx == 0 {
                    0
                } else {
                    list.get((val_idx - 1) % list.len().max(1))
                        .copied()
                        .unwrap_or(0)
                };
                let f = field % 2;
                let cmd = format!("write {obj} {f} {val}");
                if let Some(m) = self.machines.get_mut(a) {
                    let reply = m.answer(&cmd);
                    if let Some(slot) = self.active.get_mut(a) {
                        *slot = ActiveReq::Write {
                            obj,
                            field: f,
                            val,
                            wrote_count: 0,
                            steps: 1,
                        };
                    }
                    self.process_app_op(a, &reply)?;
                }
            }
            Op::New { app } => {
                let a = app % self.apps;
                if !matches!(self.active.get(a), Some(ActiveReq::Idle)) {
                    return Ok(());
                }
                if self.held_count(a) >= 6 || !self.has_free() {
                    return Ok(());
                }
                if let Some(m) = self.machines.get_mut(a) {
                    let reply = m.answer("new");
                    if let Some(slot) = self.active.get_mut(a) {
                        *slot = ActiveReq::New {
                            taken: None,
                            steps: 1,
                        };
                    }
                    self.process_app_op(a, &reply)?;
                }
            }
            Op::Drop { app, obj_idx } => {
                let a = app % self.apps;
                if !matches!(self.active.get(a), Some(ActiveReq::Idle)) {
                    return Ok(());
                }
                let list = self.held_list(a);
                let droppable: Vec<u32> = list.into_iter().filter(|&o| o != 1).collect();
                let Some(&obj) = droppable.get(obj_idx % droppable.len().max(1)) else {
                    return Ok(());
                };
                if let Some(h) = self.held.get_mut(a) {
                    *h &= !bit(obj);
                }
                if let Some(m) = self.machines.get_mut(a) {
                    let reply = m.answer(&format!("drop {obj}"));
                    if let Some(slot) = self.active.get_mut(a) {
                        *slot = ActiveReq::Drop { steps: 1 };
                    }
                    self.process_app_op(a, &reply)?;
                }
            }
            Op::Rest { app } => {
                let a = app % self.apps;
                if !matches!(self.active.get(a), Some(ActiveReq::Idle)) {
                    return Ok(());
                }
                if let Some(m) = self.machines.get_mut(a) {
                    let reply = m.answer("rest");
                    if let Some(slot) = self.active.get_mut(a) {
                        *slot = ActiveReq::Rest { steps: 1 };
                    }
                    self.process_app_op(a, &reply)?;
                }
            }
            Op::StepApp { app } => {
                let a = app % self.apps;
                let _ = self.step_app(a);
            }
            Op::StartCollect => {
                if !self.collecting {
                    let g = self.garbage_mask();
                    self.garbage_at_collect_start
                        .push((self.col_count, g, self.alloc_gen.clone()));
                    self.collecting = true;
                    self.col_steps = 1;
                    self.col_since_pause = 1;
                    let reply = self.collector.answer("collect");
                    self.process_col_op(&reply)?;
                }
            }
            Op::StepCollector => {
                let _ = self.step_col()?;
            }
        }
        Ok(())
    }

    fn process_app_op(&mut self, app: usize, reply: &str) -> Result<bool, String> {
        let mut parts = reply.split_whitespace();
        let kind = parts.next().unwrap_or("");
        if let Some(req) = self.active.get_mut(app) {
            let steps = match req {
                ActiveReq::Idle => 0,
                ActiveReq::Read { steps, .. }
                | ActiveReq::Write { steps, .. }
                | ActiveReq::New { steps, .. }
                | ActiveReq::Drop { steps, .. }
                | ActiveReq::Rest { steps } => {
                    *steps += 1;
                    *steps
                }
            };
            if steps > 40 {
                return Err(format!("R4 violated: app {app} exceeded 40 steps"));
            }
        }

        if kind == "done" {
            let ans_val = parts
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let prev = self.active.get(app).cloned().unwrap_or(ActiveReq::Idle);
            match prev {
                ActiveReq::Read {
                    seen_vals,
                    seen_obj,
                    ..
                } => {
                    let b = if ans_val == 0 { 1_u32 } else { bit(ans_val) };
                    if (seen_vals & b) == 0 {
                        return Err(format!(
                            "R3 violated: read returned {ans_val} which was never in the field"
                        ));
                    }
                    if let Some((o, g)) = seen_obj {
                        let oi = usize::try_from(o).unwrap_or(0);
                        if o == ans_val
                            && (self.free.get(oi).copied() == Some(true)
                                || self.alloc_gen.get(oi).copied().unwrap_or(0) != g)
                        {
                            return Err(format!(
                                "R1 violated: read returned object {o} freed since seen"
                            ));
                        }
                    }
                    if ans_val != 0
                        && let Some(h) = self.held.get_mut(app)
                    {
                        *h |= bit(ans_val);
                    }
                }
                ActiveReq::Write { wrote_count, .. } => {
                    if wrote_count != 1 {
                        return Err(format!(
                            "R3 violated: write wrote {wrote_count} times instead of 1"
                        ));
                    }
                }
                ActiveReq::New { taken, .. } => {
                    if let Some((o, g)) = taken {
                        let oi = usize::try_from(o).unwrap_or(0);
                        if o != ans_val
                            || self.free.get(oi).copied() == Some(true)
                            || self.alloc_gen.get(oi).copied().unwrap_or(0) != g
                        {
                            return Err(format!(
                                "R1 violated: new returned object {ans_val} freed since taken"
                            ));
                        }
                    }
                    if ans_val != 0
                        && let Some(h) = self.held.get_mut(app)
                    {
                        *h |= bit(ans_val);
                    }
                }
                ActiveReq::Idle | ActiveReq::Drop { .. } | ActiveReq::Rest { .. } => {}
            }
            if let Some(slot) = self.active.get_mut(app) {
                *slot = ActiveReq::Idle;
            }
            return Ok(true);
        }

        let resp = match kind {
            "get" => {
                let o = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let f = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let oi = usize::try_from(o).unwrap_or(0);
                let v = self
                    .fields
                    .get(oi)
                    .and_then(|arr| arr.get(f))
                    .copied()
                    .unwrap_or(0);
                if let Some(ActiveReq::Read {
                    seen_vals,
                    seen_obj,
                    obj,
                    field,
                    ..
                }) = self.active.get_mut(app)
                    && *obj == o
                    && usize::try_from(*field).unwrap_or(0) == f
                {
                    *seen_vals |= if v == 0 { 1_u32 } else { bit(v) };
                    if v != 0 {
                        let vi = usize::try_from(v).unwrap_or(0);
                        *seen_obj = Some((v, self.alloc_gen.get(vi).copied().unwrap_or(0)));
                    }
                }
                v.to_string()
            }
            "put" => {
                let o = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let f = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let v = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let oi = usize::try_from(o).unwrap_or(0);
                if let Some(arr) = self.fields.get_mut(oi)
                    && let Some(slot) = arr.get_mut(f)
                {
                    *slot = v;
                }
                if let Some(ActiveReq::Write {
                    wrote_count,
                    obj,
                    field,
                    val,
                    ..
                }) = self.active.get_mut(app)
                {
                    if *obj == o && usize::try_from(*field).unwrap_or(0) == f && *val == v {
                        *wrote_count += 1;
                    } else {
                        return Err(format!("R3 violated: unexpected put {o} {f} {v}"));
                    }
                } else {
                    return Err(format!("R3 violated: put outside write: {o} {f} {v}"));
                }
                "ok".to_owned()
            }
            "take" => {
                let mut found = 0_u32;
                for o in 2..=self.objects {
                    if self.free.get(o).copied() == Some(true) {
                        if let Some(slot) = self.free.get_mut(o) {
                            *slot = false;
                        }
                        if let Some(arr) = self.fields.get_mut(o) {
                            *arr = [0, 0];
                        }
                        if let Some(g) = self.alloc_gen.get_mut(o) {
                            *g += 1;
                            if let Some(ActiveReq::New { taken, .. }) = self.active.get_mut(app) {
                                *taken = Some((u32::try_from(o).unwrap_or(0), *g));
                            }
                        }
                        found = u32::try_from(o).unwrap_or(0);
                        break;
                    }
                }
                found.to_string()
            }
            _ => Self::exec_word_op(&mut self.words, reply),
        };
        if let Some(m) = self.machines.get_mut(app) {
            let next_reply = m.answer(&resp);
            return self.process_app_op(app, &next_reply);
        }
        Ok(false)
    }

    fn step_app(&mut self, app: usize) -> bool {
        matches!(self.active.get(app), Some(ActiveReq::Idle))
    }

    fn process_col_op(&mut self, reply: &str) -> Result<bool, String> {
        let mut parts = reply.split_whitespace();
        let kind = parts.next().unwrap_or("");
        self.col_steps += 1;
        if self.col_steps > 4000 {
            return Err("R5 violated: collect exceeded 4000 steps".to_owned());
        }
        if kind == "pause" {
            self.col_since_pause = 0;
            return Ok(false);
        }
        self.col_since_pause += 1;
        if self.col_since_pause > 1500 {
            return Err("R5 violated: collect exceeded 1500 steps without pause".to_owned());
        }
        if kind == "done" {
            self.collecting = false;
            self.col_count += 1;
            let finished = self.col_count;
            let mut keep = Vec::new();
            for (started_at, gmask, gens) in self.garbage_at_collect_start.drain(..) {
                if finished >= started_at + 2 {
                    for o in 1..=self.objects {
                        let ou = u32::try_from(o).unwrap_or(0);
                        let same_gen = self.alloc_gen.get(o).copied().unwrap_or(0)
                            == gens.get(o).copied().unwrap_or(0);
                        if (gmask & bit(ou)) != 0
                            && self.free.get(o).copied() == Some(false)
                            && same_gen
                        {
                            return Err(format!(
                                "R2 violated: garbage object {o} from collect {started_at} still allocated after collect {finished}"
                            ));
                        }
                    }
                } else {
                    keep.push((started_at, gmask, gens));
                }
            }
            self.garbage_at_collect_start = keep;
            return Ok(true);
        }

        let resp = match kind {
            "get" => {
                let o = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let f = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let oi = usize::try_from(o).unwrap_or(0);
                let v = self
                    .fields
                    .get(oi)
                    .and_then(|arr| arr.get(f))
                    .copied()
                    .unwrap_or(0);
                v.to_string()
            }
            "free" => {
                let o = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let oi = usize::try_from(o).unwrap_or(0);
                if self.free.get(oi).copied() == Some(true) {
                    return Err(format!(
                        "R1 violated: free called on already free object {o}"
                    ));
                }
                let live = self.live_mask();
                if (live & bit(o)) != 0 {
                    return Err(format!("R1 violated: free called on live object {o}"));
                }
                if let Some(slot) = self.free.get_mut(oi) {
                    *slot = true;
                }
                if let Some(arr) = self.fields.get_mut(oi) {
                    *arr = [0, 0];
                }
                "ok".to_owned()
            }
            _ => Self::exec_word_op(&mut self.words, reply),
        };
        let next = self.collector.answer(&resp);
        self.process_col_op(&next)
    }

    fn step_col(&mut self) -> Result<bool, String> {
        if !self.collecting {
            return Ok(true);
        }
        let next = self.collector.answer("ok");
        self.process_col_op(&next)
    }

    fn run_rest_all_and_collect(&mut self) -> Result<(), String> {
        if !self.collecting {
            self.start_app_req(Op::StartCollect)?;
        }
        for _ in 0..50 {
            if !self.collecting {
                break;
            }
            for a in 0..self.apps {
                self.start_app_req(Op::Rest { app: a })?;
            }
            self.step_col()?;
        }
        if self.collecting {
            return Err(
                "R5 violated: collect did not finish when all threads took turns".to_owned(),
            );
        }
        Ok(())
    }
}

fn ops_strategy() -> impl Strategy<Value = (usize, usize, Vec<Op>)> {
    (1_usize..=4, 4_usize..=16).prop_flat_map(|(apps, objects)| {
        let op = prop_oneof![
            (0_usize..apps, 0_usize..6, 0_u32..2).prop_map(|(app, obj_idx, field)| Op::Read {
                app,
                obj_idx,
                field,
            }),
            (0_usize..apps, 0_usize..6, 0_u32..2, 0_usize..7).prop_map(
                |(app, obj_idx, field, val_idx)| Op::Write {
                    app,
                    obj_idx,
                    field,
                    val_idx,
                }
            ),
            (0_usize..apps).prop_map(|app| Op::New { app }),
            (0_usize..apps, 0_usize..6).prop_map(|(app, obj_idx)| Op::Drop { app, obj_idx }),
            (0_usize..apps).prop_map(|app| Op::Rest { app }),
            (0_usize..apps).prop_map(|app| Op::StepApp { app }),
            Just(Op::StartCollect),
            Just(Op::StepCollector),
        ];
        (Just(apps), Just(objects), prop::collection::vec(op, 1..60))
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_respect_all_rules((apps, objects, ops) in ops_strategy()) {
        let mut world = World::new(apps, objects);
        for op in ops {
            let res = world.start_app_req(op);
            prop_assert!(res.is_ok(), "{:?}", res);
        }
        let r1 = world.run_rest_all_and_collect();
        prop_assert!(r1.is_ok(), "{:?}", r1);
        let r2 = world.run_rest_all_and_collect();
        prop_assert!(r2.is_ok(), "{:?}", r2);
    }
}

#[test]
fn check_catches_freeing_live_object() {
    let mut world = World::new(1, 4);
    let res = world.process_col_op("free 1");
    assert!(res.is_err());
}

#[test]
fn check_catches_double_free() {
    let mut world = World::new(1, 4);
    let res = world.process_col_op("free 2");
    assert!(res.is_err());
}

#[test]
fn check_catches_r2_uncollected_garbage() {
    let mut world = World::new(1, 4);
    if let Some(slot) = world.free.get_mut(2) {
        *slot = false;
    }
    let gens = world.alloc_gen.clone();
    world.garbage_at_collect_start.push((0, bit(2), gens));
    world.col_count = 1;
    let res = world.process_col_op("done");
    assert!(res.is_err());
}

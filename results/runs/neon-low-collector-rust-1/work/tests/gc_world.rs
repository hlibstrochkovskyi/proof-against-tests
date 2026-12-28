use proptest::prelude::*;
use solution::Machine;
use std::collections::{BTreeSet, VecDeque};

trait ThreadMachine {
    fn answer(&mut self, line: &str) -> String;
}

impl ThreadMachine for Machine {
    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleViolation {
    R1FreeLiveOrFree,
    R1ReturnedFreedObject,
    R2GarbageNotFreed,
    R3DishonestRead,
    R3DishonestWrite,
    R4AppTooManySteps,
    R5CollectTooManySteps,
    R5CollectNoPause,
    ProtocolError,
}

#[derive(Clone, Debug)]
enum AppInFlight {
    Init,
    Read {
        obj: usize,
        field: usize,
        allowed_vals: BTreeSet<u32>,
        seen: Vec<(usize, u64)>,
    },
    Write {
        obj: usize,
        field: usize,
        val: u32,
        writes_done: u32,
    },
    New {
        taken: Option<(usize, u64)>,
    },
    Drop {
        obj: usize,
    },
    Rest,
}

struct AppThread<M> {
    machine: M,
    held: BTreeSet<usize>,
    in_flight: Option<AppInFlight>,
    pending_reply: Option<String>,
    req_steps: usize,
}

struct CollectorThread<M> {
    machine: M,
    in_flight: bool,
    pending_reply: Option<String>,
    collect_steps: usize,
    steps_since_pause: usize,
    paused: bool,
}

struct World<M> {
    objects: usize,
    allocated: Vec<bool>,
    fields: Vec<[u32; 2]>,
    free_gen: Vec<u64>,
    words: [u32; 128],
    apps: Vec<AppThread<M>>,
    collector: CollectorThread<M>,
    pending_garbage_prev: Vec<(usize, u64)>,
    pending_garbage_curr: Vec<(usize, u64)>,
    violation: Option<RuleViolation>,
}

impl<M: ThreadMachine> World<M> {
    fn new(
        apps_count: usize,
        objects: usize,
        one_based_apps: bool,
        mut make: impl FnMut() -> M,
    ) -> Self {
        let mut allocated = vec![false; objects + 1];
        allocated[1] = true;
        let fields = vec![[0, 0]; objects + 1];
        let free_gen = vec![0; objects + 1];

        let mut apps = Vec::with_capacity(apps_count);
        for idx in 0..apps_count {
            let id = if one_based_apps { idx + 1 } else { idx };
            let mut held = BTreeSet::new();
            held.insert(1);
            let mut machine = make();
            let init_cmd = format!("app {id} {apps_count} {objects}");
            let first_out = machine.answer(&init_cmd);
            let (in_flight, pending_reply) = if first_out == "done" {
                (None, None)
            } else {
                (Some(AppInFlight::Init), Some(first_out))
            };
            apps.push(AppThread {
                machine,
                held,
                in_flight,
                pending_reply,
                req_steps: 0,
            });
        }

        let mut col_machine = make();
        let col_init = format!("collector {apps_count} {objects}");
        let col_out = col_machine.answer(&col_init);
        assert_eq!(col_out, "done");

        let mut world = Self {
            objects,
            allocated,
            fields,
            free_gen,
            words: [0; 128],
            apps,
            collector: CollectorThread {
                machine: col_machine,
                in_flight: false,
                pending_reply: None,
                collect_steps: 0,
                steps_since_pause: 0,
                paused: false,
            },
            pending_garbage_prev: Vec::new(),
            pending_garbage_curr: Vec::new(),
            violation: None,
        };
        for idx in 0..apps_count {
            while world.apps[idx].in_flight.is_some() {
                world.step_app(idx);
            }
        }
        world
    }

    fn set_violation(&mut self, v: RuleViolation) {
        if self.violation.is_none() {
            self.violation = Some(v);
        }
    }

    fn live_set(&self, include_in_flight_seen: bool) -> BTreeSet<usize> {
        let mut live = BTreeSet::new();
        let mut queue = VecDeque::new();
        live.insert(1);
        queue.push_back(1);
        for app in &self.apps {
            for &obj in &app.held {
                if live.insert(obj) {
                    queue.push_back(obj);
                }
            }
            if include_in_flight_seen {
                match &app.in_flight {
                    Some(AppInFlight::Read { seen, .. }) => {
                        for &(obj, _) in seen {
                            if obj != 0 && live.insert(obj) {
                                queue.push_back(obj);
                            }
                        }
                    }
                    Some(AppInFlight::New {
                        taken: Some((obj, _)),
                    }) => {
                        if live.insert(*obj) {
                            queue.push_back(*obj);
                        }
                    }
                    Some(
                        AppInFlight::Init
                        | AppInFlight::Write { .. }
                        | AppInFlight::New { taken: None }
                        | AppInFlight::Drop { .. }
                        | AppInFlight::Rest,
                    )
                    | None => {}
                }
            }
        }
        while let Some(obj) = queue.pop_front() {
            for val in self.fields[obj] {
                let child = usize::try_from(val).unwrap_or(0);
                if child != 0 && child <= self.objects && live.insert(child) {
                    queue.push_back(child);
                }
            }
        }
        live
    }

    fn free_objects_count(&self) -> usize {
        (2..=self.objects).filter(|&o| !self.allocated[o]).count()
    }

    fn pending_takes_count(&self) -> usize {
        self.apps
            .iter()
            .filter(|a| matches!(a.in_flight, Some(AppInFlight::New { taken: None })))
            .count()
    }

    fn has_free_object_for_new(&self) -> bool {
        self.free_objects_count() > self.pending_takes_count()
    }

    fn take_free_object(&mut self) -> Option<usize> {
        for o in 2..=self.objects {
            if !self.allocated[o] {
                self.allocated[o] = true;
                self.fields[o] = [0, 0];
                return Some(o);
            }
        }
        None
    }

    fn notify_field_change(&mut self, obj: usize, field: usize, new_val: u32) {
        for app in &mut self.apps {
            if let Some(AppInFlight::Read {
                obj: ro,
                field: rf,
                allowed_vals,
                ..
            }) = &mut app.in_flight
                && *ro == obj
                && *rf == field
            {
                allowed_vals.insert(new_val);
            }
        }
    }

    fn start_app_req(
        &mut self,
        app_idx: usize,
        choice: u8,
        obj_pick: u8,
        field_pick: u8,
        val_pick: u8,
    ) {
        if self.apps[app_idx].in_flight.is_some() {
            return;
        }
        let held_vec: Vec<usize> = self.apps[app_idx].held.iter().copied().collect();
        let obj = held_vec[usize::from(obj_pick) % held_vec.len()];
        let field = usize::from(field_pick % 2);
        let can_new = self.apps[app_idx].held.len() < 6 && self.has_free_object_for_new();
        let can_read = self.apps[app_idx].held.len() < 6;
        let droppable: Vec<usize> = held_vec.iter().copied().filter(|&o| o != 1).collect();

        let (cmd, req) = match choice % 5 {
            0 if can_read => {
                let mut allowed_vals = BTreeSet::new();
                allowed_vals.insert(self.fields[obj][field]);
                (
                    format!("read {obj} {field}"),
                    AppInFlight::Read {
                        obj,
                        field,
                        allowed_vals,
                        seen: Vec::new(),
                    },
                )
            }
            1 => {
                let val = if usize::from(val_pick) % (held_vec.len() + 1) == 0 {
                    0
                } else {
                    let target = held_vec[usize::from(val_pick) % held_vec.len()];
                    u32::try_from(target).unwrap_or(0)
                };
                (
                    format!("write {obj} {field} {val}"),
                    AppInFlight::Write {
                        obj,
                        field,
                        val,
                        writes_done: 0,
                    },
                )
            }
            2 if can_new => ("new".to_owned(), AppInFlight::New { taken: None }),
            3 if !droppable.is_empty() => {
                let target = droppable[usize::from(obj_pick) % droppable.len()];
                (format!("drop {target}"), AppInFlight::Drop { obj: target })
            }
            _ => ("rest".to_owned(), AppInFlight::Rest),
        };

        let out = self.apps[app_idx].machine.answer(&cmd);
        self.apps[app_idx].req_steps = 0;
        self.apps[app_idx].in_flight = Some(req);
        if out.starts_with("done") {
            self.finish_app_req(app_idx, &out);
        } else {
            self.apps[app_idx].pending_reply = Some(out);
        }
    }

    fn finish_app_req(&mut self, app_idx: usize, out: &str) {
        let Some(req) = self.apps[app_idx].in_flight.take() else {
            return;
        };
        self.apps[app_idx].pending_reply = None;
        match req {
            AppInFlight::Init | AppInFlight::Rest => {
                if out != "done" {
                    self.set_violation(RuleViolation::ProtocolError);
                }
            }
            AppInFlight::Drop { obj } => {
                if out != "done" {
                    self.set_violation(RuleViolation::ProtocolError);
                }
                self.apps[app_idx].held.remove(&obj);
            }
            AppInFlight::Write { writes_done, .. } => {
                if out != "done" {
                    self.set_violation(RuleViolation::ProtocolError);
                }
                if writes_done != 1 {
                    self.set_violation(RuleViolation::R3DishonestWrite);
                }
            }
            AppInFlight::Read {
                allowed_vals, seen, ..
            } => {
                let Some(val_str) = out.strip_prefix("done ") else {
                    self.set_violation(RuleViolation::ProtocolError);
                    return;
                };
                let Ok(val) = val_str.parse::<u32>() else {
                    self.set_violation(RuleViolation::ProtocolError);
                    return;
                };
                if !allowed_vals.contains(&val) {
                    self.set_violation(RuleViolation::R3DishonestRead);
                }
                let obj = usize::try_from(val).unwrap_or(0);
                if obj != 0 {
                    let valid = obj <= self.objects
                        && self.allocated[obj]
                        && seen
                            .iter()
                            .any(|&(s_obj, s_gen)| s_obj == obj && s_gen == self.free_gen[obj]);
                    if !valid {
                        self.set_violation(RuleViolation::R1ReturnedFreedObject);
                    }
                    self.apps[app_idx].held.insert(obj);
                }
            }
            AppInFlight::New { taken } => {
                let Some(val_str) = out.strip_prefix("done ") else {
                    self.set_violation(RuleViolation::ProtocolError);
                    return;
                };
                let Ok(val) = val_str.parse::<u32>() else {
                    self.set_violation(RuleViolation::ProtocolError);
                    return;
                };
                let obj = usize::try_from(val).unwrap_or(0);
                let valid = matches!(taken, Some((t_obj, t_gen)) if t_obj == obj && t_gen == self.free_gen[obj] && self.allocated[obj]);
                if !valid {
                    self.set_violation(RuleViolation::R1ReturnedFreedObject);
                }
                if obj != 0 && obj <= self.objects {
                    self.apps[app_idx].held.insert(obj);
                }
            }
        }
    }

    fn step_app(&mut self, app_idx: usize) {
        let Some(op) = self.apps[app_idx].pending_reply.take() else {
            return;
        };
        self.apps[app_idx].req_steps += 1;
        if self.apps[app_idx].req_steps > 40 {
            self.set_violation(RuleViolation::R4AppTooManySteps);
            return;
        }
        let reply = self.exec_app_op(app_idx, &op);
        let next = self.apps[app_idx].machine.answer(&reply);
        if next.starts_with("done") {
            self.finish_app_req(app_idx, &next);
        } else {
            self.apps[app_idx].pending_reply = Some(next);
        }
    }

    fn exec_shared_op(&mut self, parts: &[&str]) -> Option<String> {
        match *parts.first()? {
            "load" => {
                let w: usize = parts.get(1)?.parse().ok()?;
                Some(self.words[w].to_string())
            }
            "store" => {
                let w: usize = parts.get(1)?.parse().ok()?;
                let v: u32 = parts.get(2)?.parse().ok()?;
                self.words[w] = v;
                Some("ok".to_owned())
            }
            "cas" => {
                let w: usize = parts.get(1)?.parse().ok()?;
                let old: u32 = parts.get(2)?.parse().ok()?;
                let new: u32 = parts.get(3)?.parse().ok()?;
                let seen = self.words[w];
                if seen == old {
                    self.words[w] = new;
                }
                Some(seen.to_string())
            }
            "add" => {
                let w: usize = parts.get(1)?.parse().ok()?;
                let d: u32 = parts.get(2)?.parse().ok()?;
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(d);
                Some(seen.to_string())
            }
            _ => None,
        }
    }

    fn exec_app_op(&mut self, app_idx: usize, op: &str) -> String {
        let parts: Vec<&str> = op.split(' ').collect();
        if let Some(res) = self.exec_shared_op(&parts) {
            return res;
        }
        match parts.first().copied().unwrap_or("") {
            "get" => {
                let o: usize = parts[1].parse().unwrap();
                let f: usize = parts[2].parse().unwrap();
                let val = self.fields[o][f];
                if let Some(AppInFlight::Read { seen, .. }) = &mut self.apps[app_idx].in_flight {
                    let v_obj = usize::try_from(val).unwrap_or(0);
                    if v_obj != 0 && v_obj <= self.objects {
                        seen.push((v_obj, self.free_gen[v_obj]));
                    }
                }
                val.to_string()
            }
            "put" => {
                let o: usize = parts[1].parse().unwrap();
                let f: usize = parts[2].parse().unwrap();
                let v: u32 = parts[3].parse().unwrap();
                if let Some(AppInFlight::Write {
                    obj,
                    field,
                    val,
                    writes_done,
                }) = &mut self.apps[app_idx].in_flight
                {
                    if *obj == o && *field == f && *val == v {
                        *writes_done += 1;
                    } else {
                        self.set_violation(RuleViolation::R3DishonestWrite);
                    }
                } else {
                    self.set_violation(RuleViolation::R3DishonestWrite);
                }
                self.fields[o][f] = v;
                self.notify_field_change(o, f, v);
                "ok".to_owned()
            }
            "take" => {
                if let Some(o) = self.take_free_object() {
                    if let Some(AppInFlight::New { taken }) = &mut self.apps[app_idx].in_flight {
                        *taken = Some((o, self.free_gen[o]));
                    }
                    o.to_string()
                } else {
                    self.set_violation(RuleViolation::ProtocolError);
                    "0".to_owned()
                }
            }
            _ => {
                self.set_violation(RuleViolation::ProtocolError);
                "ok".to_owned()
            }
        }
    }

    fn start_collect(&mut self) {
        if self.collector.in_flight {
            return;
        }
        let live_or_seen = self.live_set(true);
        let mut garbage = Vec::new();
        for o in 2..=self.objects {
            if self.allocated[o] && !live_or_seen.contains(&o) {
                garbage.push((o, self.free_gen[o]));
            }
        }
        self.pending_garbage_prev = std::mem::take(&mut self.pending_garbage_curr);
        self.pending_garbage_curr = garbage;

        self.collector.in_flight = true;
        self.collector.collect_steps = 0;
        self.collector.steps_since_pause = 0;
        self.collector.paused = false;
        let out = self.collector.machine.answer("collect");
        if out == "done" {
            self.finish_collect();
        } else {
            self.collector.pending_reply = Some(out);
        }
    }

    fn finish_collect(&mut self) {
        self.collector.in_flight = false;
        self.collector.pending_reply = None;
        let prev = std::mem::take(&mut self.pending_garbage_prev);
        for (obj, gen_at_start) in prev {
            if self.free_gen[obj] == gen_at_start {
                self.set_violation(RuleViolation::R2GarbageNotFreed);
            }
        }
    }

    fn step_collector(&mut self, check_total_steps: bool) {
        let Some(op) = self.collector.pending_reply.take() else {
            return;
        };
        self.collector.collect_steps += 1;
        if check_total_steps && self.collector.collect_steps > 4000 {
            self.set_violation(RuleViolation::R5CollectTooManySteps);
            return;
        }
        let parts: Vec<&str> = op.split(' ').collect();
        if parts.first().copied() == Some("pause") {
            self.collector.steps_since_pause = 0;
            self.collector.paused = true;
        } else {
            self.collector.steps_since_pause += 1;
            self.collector.paused = false;
            if self.collector.steps_since_pause > 1500 {
                self.set_violation(RuleViolation::R5CollectNoPause);
                return;
            }
        }
        let reply = if let Some(res) = self.exec_shared_op(&parts) {
            res
        } else {
            match parts.first().copied().unwrap_or("") {
                "get" => {
                    let o: usize = parts[1].parse().unwrap();
                    let f: usize = parts[2].parse().unwrap();
                    self.fields[o][f].to_string()
                }
                "free" => {
                    let o: usize = parts[1].parse().unwrap();
                    let live = self.live_set(false);
                    if !self.allocated[o] || live.contains(&o) {
                        self.set_violation(RuleViolation::R1FreeLiveOrFree);
                    }
                    self.allocated[o] = false;
                    self.fields[o] = [0, 0];
                    self.free_gen[o] += 1;
                    "ok".to_owned()
                }
                "pause" => "ok".to_owned(),
                "put" | "swap" => {
                    self.set_violation(RuleViolation::R3DishonestWrite);
                    "ok".to_owned()
                }
                _ => {
                    self.set_violation(RuleViolation::ProtocolError);
                    "ok".to_owned()
                }
            }
        };
        let next = self.collector.machine.answer(&reply);
        if next == "done" {
            self.finish_collect();
        } else {
            self.collector.pending_reply = Some(next);
        }
    }

    fn drain_collect_fair(&mut self) {
        if !self.collector.in_flight {
            self.start_collect();
        }
        let mut guard = 0usize;
        while self.collector.in_flight && self.violation.is_none() {
            guard += 1;
            if guard > 20_000 {
                self.set_violation(RuleViolation::R5CollectTooManySteps);
                break;
            }
            for idx in 0..self.apps.len() {
                if self.apps[idx].in_flight.is_some() {
                    self.step_app(idx);
                }
            }
            self.step_collector(true);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ScheduleStep {
    who: u8,
    req_choice: u8,
    obj_pick: u8,
    field_pick: u8,
    val_pick: u8,
}

fn schedule_strategy() -> impl Strategy<Value = (usize, usize, bool, Vec<ScheduleStep>)> {
    let apps = 1usize..=4;
    let objects = 4usize..=16;
    let one_based = any::<bool>();
    let step = (
        any::<u8>(),
        any::<u8>(),
        any::<u8>(),
        any::<u8>(),
        any::<u8>(),
    )
        .prop_map(
            |(who, req_choice, obj_pick, field_pick, val_pick)| ScheduleStep {
                who,
                req_choice,
                obj_pick,
                field_pick,
                val_pick,
            },
        );
    (
        apps,
        objects,
        one_based,
        prop::collection::vec(step, 20..200),
    )
}

fn run_schedule<M: ThreadMachine>(
    apps: usize,
    objects: usize,
    one_based: bool,
    steps: &[ScheduleStep],
    make: impl FnMut() -> M,
) -> Option<RuleViolation> {
    let mut world = World::new(apps, objects, one_based, make);
    for step in steps {
        if world.violation.is_some() {
            return world.violation;
        }
        let total = apps + 1;
        let pick = usize::from(step.who) % total;
        if pick < apps {
            if world.apps[pick].in_flight.is_some() {
                world.step_app(pick);
            } else {
                world.start_app_req(
                    pick,
                    step.req_choice,
                    step.obj_pick,
                    step.field_pick,
                    step.val_pick,
                );
            }
        } else if world.collector.in_flight {
            world.step_collector(false);
        } else {
            world.start_collect();
        }
    }
    world.drain_collect_fair();
    world.drain_collect_fair();
    world.violation
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_satisfy_all_rules((apps, objects, one_based, steps) in schedule_strategy()) {
        prop_assert_eq!(run_schedule(apps, objects, one_based, &steps, Machine::new), None);
    }

    #[test]
    fn fair_collect_under_busy_apps_satisfies_r5((apps, objects, one_based, steps) in schedule_strategy()) {
        let mut world = World::new(apps, objects, one_based, Machine::new);
        let mut step_iter = steps.iter().cycle();
        for _ in 0..3 {
            world.start_collect();
            while world.collector.in_flight && world.violation.is_none() {
                for idx in 0..apps {
                    if world.apps[idx].in_flight.is_some() {
                        world.step_app(idx);
                    } else if let Some(s) = step_iter.next() {
                        world.start_app_req(idx, s.req_choice, s.obj_pick, s.field_pick, s.val_pick);
                    }
                }
                world.step_collector(true);
            }
        }
        prop_assert_eq!(world.violation, None);
    }
}

struct BugFreeObject1(Machine);
impl ThreadMachine for BugFreeObject1 {
    fn answer(&mut self, line: &str) -> String {
        if line == "collect" {
            return "free 1".to_owned();
        }
        self.0.answer(line)
    }
}

struct BugNeverFree(Machine);
impl ThreadMachine for BugNeverFree {
    fn answer(&mut self, line: &str) -> String {
        if line == "collect" {
            return "done".to_owned();
        }
        self.0.answer(line)
    }
}

struct BugDishonestRead(Machine);
impl ThreadMachine for BugDishonestRead {
    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("read ") {
            return "done 99".to_owned();
        }
        self.0.answer(line)
    }
}

struct BugDishonestWrite(Machine);
impl ThreadMachine for BugDishonestWrite {
    fn answer(&mut self, line: &str) -> String {
        if line.starts_with("write ") {
            return "done".to_owned();
        }
        self.0.answer(line)
    }
}

struct BugAppTooManySteps {
    inner: Machine,
    spinning: bool,
}
impl ThreadMachine for BugAppTooManySteps {
    fn answer(&mut self, line: &str) -> String {
        if line == "rest" {
            self.spinning = true;
            return "load 0".to_owned();
        }
        if self.spinning {
            return "load 0".to_owned();
        }
        self.inner.answer(line)
    }
}

struct BugCollectNoPause {
    inner: Machine,
    spinning: bool,
}
impl ThreadMachine for BugCollectNoPause {
    fn answer(&mut self, line: &str) -> String {
        if line == "collect" {
            self.spinning = true;
            return "load 0".to_owned();
        }
        if self.spinning {
            return "load 0".to_owned();
        }
        self.inner.answer(line)
    }
}

#[test]
fn check_catches_r1_bug() {
    let mut world = World::new(1, 4, false, || BugFreeObject1(Machine::new()));
    world.start_collect();
    world.step_collector(true);
    assert_eq!(world.violation, Some(RuleViolation::R1FreeLiveOrFree));
}

#[test]
fn check_catches_r2_bug() {
    let mut world = World::new(1, 4, false, || BugNeverFree(Machine::new()));
    world.start_app_req(0, 2, 0, 0, 0);
    while world.apps[0].in_flight.is_some() {
        world.step_app(0);
    }
    world.start_app_req(0, 3, 0, 0, 0);
    while world.apps[0].in_flight.is_some() {
        world.step_app(0);
    }
    world.drain_collect_fair();
    world.drain_collect_fair();
    assert_eq!(world.violation, Some(RuleViolation::R2GarbageNotFreed));
}

#[test]
fn check_catches_r3_read_bug() {
    let mut world = World::new(1, 4, false, || BugDishonestRead(Machine::new()));
    world.start_app_req(0, 0, 0, 0, 0);
    assert_eq!(world.violation, Some(RuleViolation::R3DishonestRead));
}

#[test]
fn check_catches_r3_write_bug() {
    let mut world = World::new(1, 4, false, || BugDishonestWrite(Machine::new()));
    world.start_app_req(0, 1, 0, 0, 0);
    assert_eq!(world.violation, Some(RuleViolation::R3DishonestWrite));
}

#[test]
fn check_catches_r4_bug() {
    let mut world = World::new(1, 4, false, || BugAppTooManySteps {
        inner: Machine::new(),
        spinning: false,
    });
    world.start_app_req(0, 4, 0, 0, 0);
    while world.apps[0].in_flight.is_some() && world.violation.is_none() {
        world.step_app(0);
    }
    assert_eq!(world.violation, Some(RuleViolation::R4AppTooManySteps));
}

#[test]
fn check_catches_r5_bug() {
    let mut world = World::new(1, 4, false, || BugCollectNoPause {
        inner: Machine::new(),
        spinning: false,
    });
    world.drain_collect_fair();
    assert_eq!(world.violation, Some(RuleViolation::R5CollectNoPause));
}

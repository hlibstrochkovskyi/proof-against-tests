use std::collections::{HashSet, VecDeque};

use proptest::prelude::*;
use solution::Machine;

trait ThreadMachine {
    fn answer(&mut self, line: &str) -> String;
}

impl ThreadMachine for Machine {
    fn answer(&mut self, line: &str) -> String {
        Machine::answer(self, line)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Violation {
    Protocol(String),
    R1FreeLive {
        obj: u8,
    },
    R1FreeAlreadyFree {
        obj: u8,
    },
    R1ReadFreed {
        app: usize,
        obj: u8,
    },
    R1NewFreed {
        app: usize,
        obj: u8,
    },
    R2GarbageNotFreed {
        mask: u32,
    },
    R3DishonestRead {
        app: usize,
        obj: u8,
        field: usize,
        got: u8,
        allowed_mask: u32,
    },
    R3WriteCount {
        app: usize,
        writes_done: u32,
    },
    R3SpuriousFieldChange {
        actor: String,
    },
    R4AppTooManySteps {
        app: usize,
        steps: u32,
    },
    R5TooManyStepsWithoutPause {
        steps: u32,
    },
    R5CollectTooManySteps {
        steps: u32,
    },
}

#[derive(Clone, Debug)]
enum ActiveAppReq {
    Read {
        obj: u8,
        field: usize,
        allowed_values: u32,
        seen_objs: u32,
        freed_since_seen: u32,
        steps: u32,
    },
    Write {
        obj: u8,
        field: usize,
        value: u8,
        writes_done: u32,
        seen_objs: u32,
        steps: u32,
    },
    New {
        taken_obj: Option<u8>,
        seen_objs: u32,
        freed_since_seen: u32,
        steps: u32,
    },
    Drop {
        seen_objs: u32,
        steps: u32,
    },
    Rest {
        seen_objs: u32,
        steps: u32,
    },
}

impl ActiveAppReq {
    fn seen_objs(&self) -> u32 {
        match *self {
            Self::Read { seen_objs, .. }
            | Self::Write { seen_objs, .. }
            | Self::New { seen_objs, .. }
            | Self::Drop { seen_objs, .. }
            | Self::Rest { seen_objs, .. } => seen_objs,
        }
    }

    fn record_seen(&mut self, obj: u8) {
        if obj == 0 {
            return;
        }
        let bit = 1u32 << obj;
        match self {
            Self::Read { seen_objs, .. }
            | Self::Write { seen_objs, .. }
            | Self::New { seen_objs, .. }
            | Self::Drop { seen_objs, .. }
            | Self::Rest { seen_objs, .. } => {
                *seen_objs |= bit;
            }
        }
    }

    fn notify_freed(&mut self, obj: u8) {
        let bit = 1u32 << obj;
        match self {
            Self::Read {
                seen_objs,
                freed_since_seen,
                ..
            }
            | Self::New {
                seen_objs,
                freed_since_seen,
                ..
            } => {
                if (*seen_objs & bit) != 0 {
                    *freed_since_seen |= bit;
                }
            }
            Self::Write { .. } | Self::Drop { .. } | Self::Rest { .. } => {}
        }
    }

    fn bump_steps(&mut self) -> u32 {
        match self {
            Self::Read { steps, .. }
            | Self::Write { steps, .. }
            | Self::New { steps, .. }
            | Self::Drop { steps, .. }
            | Self::Rest { steps, .. } => {
                *steps += 1;
                *steps
            }
        }
    }
}

struct AppThread {
    machine: Box<dyn ThreadMachine>,
    held: u32,
    active: Option<ActiveAppReq>,
    pending_input: Option<String>,
}

struct CollectorThread {
    machine: Box<dyn ThreadMachine>,
    active: bool,
    pending_input: Option<String>,
    total_steps: u32,
    steps_since_pause: u32,
    paused_on_last_step: bool,
}

#[derive(Clone, Copy, Debug)]
enum AppCmd {
    Read {
        obj_pick: u8,
        field: usize,
    },
    Write {
        obj_pick: u8,
        field: usize,
        val_pick: u8,
    },
    New,
    Drop {
        obj_pick: u8,
    },
    Rest,
}

struct World {
    objects: usize,
    words: [u32; 128],
    fields: Vec<[u8; 2]>,
    is_free: Vec<bool>,
    apps: Vec<AppThread>,
    collector: CollectorThread,
    pending_from_prev_collect: u32,
    pending_from_curr_collect: u32,
    enforce_r5_total: bool,
    take_selector: usize,
    last_freed: Option<u8>,
    prefer_last_freed: bool,
    violation: Option<Violation>,
    max_app_steps: u32,
    max_collect_steps: u32,
    max_collect_no_pause: u32,
}

impl World {
    fn new_with_machines(
        objects: usize,
        one_based_ids: bool,
        app_machines: Vec<Box<dyn ThreadMachine>>,
        mut collector_machine: Box<dyn ThreadMachine>,
    ) -> Self {
        let app_count = app_machines.len();
        let mut apps = Vec::with_capacity(app_count);
        let mut violation = None;

        for (idx, mut machine) in app_machines.into_iter().enumerate() {
            let id = u8::try_from(if one_based_ids { idx + 1 } else { idx }).unwrap();
            let init = format!("app {id} {app_count} {objects}");
            let reply = machine.answer(&init);
            if reply != "done" && violation.is_none() {
                violation = Some(Violation::Protocol(format!(
                    "app {id} init expected done, got {reply}"
                )));
            }
            apps.push(AppThread {
                machine,
                held: 1u32 << 1,
                active: None,
                pending_input: None,
            });
        }

        let init_col = format!("collector {app_count} {objects}");
        let col_reply = collector_machine.answer(&init_col);
        if col_reply != "done" && violation.is_none() {
            violation = Some(Violation::Protocol(format!(
                "collector init expected done, got {col_reply}"
            )));
        }

        let mut is_free = vec![true; objects + 1];
        is_free[0] = false;
        is_free[1] = false;

        Self {
            objects,
            words: [0; 128],
            fields: vec![[0, 0]; objects + 1],
            is_free,
            apps,
            collector: CollectorThread {
                machine: collector_machine,
                active: false,
                pending_input: None,
                total_steps: 0,
                steps_since_pause: 0,
                paused_on_last_step: false,
            },
            pending_from_prev_collect: 0,
            pending_from_curr_collect: 0,
            enforce_r5_total: false,
            take_selector: 0,
            last_freed: None,
            prefer_last_freed: false,
            violation,
            max_app_steps: 0,
            max_collect_steps: 0,
            max_collect_no_pause: 0,
        }
    }

    fn new_solution(apps: usize, objects: usize, one_based_ids: bool) -> Self {
        let mut app_machines: Vec<Box<dyn ThreadMachine>> = Vec::with_capacity(apps);
        for _ in 0..apps {
            app_machines.push(Box::new(Machine::new()));
        }
        let collector: Box<dyn ThreadMachine> = Box::new(Machine::new());
        Self::new_with_machines(objects, one_based_ids, app_machines, collector)
    }

    fn record_violation(&mut self, v: Violation) {
        if self.violation.is_none() {
            self.violation = Some(v);
        }
    }

    fn free_count(&self) -> usize {
        (1..=self.objects).filter(|&o| self.is_free[o]).count()
    }

    fn reach_from(&self, mut mask: u32) -> u32 {
        let mut queue = VecDeque::new();
        for o in 1..=self.objects {
            if (mask & (1u32 << o)) != 0 {
                queue.push_back(o);
            }
        }
        while let Some(o) = queue.pop_front() {
            for &field_val in &self.fields[o] {
                let child = usize::from(field_val);
                if child != 0 && (mask & (1u32 << child)) == 0 {
                    mask |= 1u32 << child;
                    queue.push_back(child);
                }
            }
        }
        mask
    }

    fn live_mask(&self) -> u32 {
        let mut roots = 1u32 << 1;
        for app in &self.apps {
            roots |= app.held;
        }
        self.reach_from(roots)
    }

    fn garbage_mask(&self) -> u32 {
        let mut roots = 1u32 << 1;
        for app in &self.apps {
            roots |= app.held;
            if let Some(req) = &app.active {
                roots |= req.seen_objs();
            }
        }
        let potentially_live = self.reach_from(roots);
        let mut garbage = 0u32;
        for (o, &free) in self
            .is_free
            .iter()
            .enumerate()
            .take(self.objects + 1)
            .skip(1)
        {
            if !free && (potentially_live & (1u32 << o)) == 0 {
                garbage |= 1u32 << o;
            }
        }
        garbage
    }

    fn notify_field_change(&mut self, obj: u8, field: usize, new_val: u8) {
        for app in &mut self.apps {
            if let Some(ActiveAppReq::Read {
                obj: r_obj,
                field: r_field,
                allowed_values,
                ..
            }) = &mut app.active
                && *r_obj == obj
                && *r_field == field
            {
                *allowed_values |= 1u32 << new_val;
            }
        }
    }

    fn held_list(&self, app_idx: usize) -> Vec<u8> {
        let mask = self.apps[app_idx].held;
        let mut out = Vec::new();
        for o in 1..=self.objects {
            if (mask & (1u32 << o)) != 0 {
                out.push(u8::try_from(o).unwrap());
            }
        }
        out
    }

    fn start_app_request(&mut self, app_idx: usize, cmd: AppCmd) -> bool {
        if self.apps[app_idx].active.is_some() {
            return false;
        }
        let held = self.held_list(app_idx);
        match cmd {
            AppCmd::Read { obj_pick, field } => {
                let pending_acquires = usize::from(self.apps[app_idx].active.is_some());
                if held.len() + pending_acquires >= 6 {
                    return self.start_app_request(app_idx, AppCmd::Drop { obj_pick });
                }
                let obj = held[usize::from(obj_pick) % held.len()];
                let init_val = self.fields[usize::from(obj)][field];
                self.apps[app_idx].active = Some(ActiveAppReq::Read {
                    obj,
                    field,
                    allowed_values: 1u32 << init_val,
                    seen_objs: 0,
                    freed_since_seen: 0,
                    steps: 0,
                });
                self.apps[app_idx].pending_input = Some(format!("read {obj} {field}"));
                true
            }
            AppCmd::Write {
                obj_pick,
                field,
                val_pick,
            } => {
                let obj = held[usize::from(obj_pick) % held.len()];
                let choices_len = held.len() + 1;
                let pick = usize::from(val_pick) % choices_len;
                let value = if pick == 0 { 0 } else { held[pick - 1] };
                self.apps[app_idx].active = Some(ActiveAppReq::Write {
                    obj,
                    field,
                    value,
                    writes_done: 0,
                    seen_objs: 0,
                    steps: 0,
                });
                self.apps[app_idx].pending_input = Some(format!("write {obj} {field} {value}"));
                true
            }
            AppCmd::New => {
                let in_flight_news = self
                    .apps
                    .iter()
                    .filter(|a| {
                        matches!(
                            a.active,
                            Some(ActiveAppReq::New {
                                taken_obj: None,
                                ..
                            })
                        )
                    })
                    .count();
                if held.len() >= 6 || self.free_count() <= in_flight_news {
                    return self.start_app_request(app_idx, AppCmd::Rest);
                }
                self.apps[app_idx].active = Some(ActiveAppReq::New {
                    taken_obj: None,
                    seen_objs: 0,
                    freed_since_seen: 0,
                    steps: 0,
                });
                self.apps[app_idx].pending_input = Some("new".to_owned());
                true
            }
            AppCmd::Drop { obj_pick } => {
                let droppable: Vec<u8> = held.into_iter().filter(|&o| o != 1).collect();
                if droppable.is_empty() {
                    return self.start_app_request(app_idx, AppCmd::Rest);
                }
                let obj = droppable[usize::from(obj_pick) % droppable.len()];
                self.apps[app_idx].held &= !(1u32 << obj);
                self.apps[app_idx].active = Some(ActiveAppReq::Drop {
                    seen_objs: 0,
                    steps: 0,
                });
                self.apps[app_idx].pending_input = Some(format!("drop {obj}"));
                true
            }
            AppCmd::Rest => {
                self.apps[app_idx].active = Some(ActiveAppReq::Rest {
                    seen_objs: 0,
                    steps: 0,
                });
                self.apps[app_idx].pending_input = Some("rest".to_owned());
                true
            }
        }
    }

    fn start_explicit_app_request(&mut self, app_idx: usize, line: &str) {
        assert!(self.apps[app_idx].active.is_none());
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts[0] {
            "read" => {
                let obj: u8 = parts[1].parse().unwrap();
                let field: usize = parts[2].parse().unwrap();
                let init_val = self.fields[usize::from(obj)][field];
                self.apps[app_idx].active = Some(ActiveAppReq::Read {
                    obj,
                    field,
                    allowed_values: 1u32 << init_val,
                    seen_objs: 0,
                    freed_since_seen: 0,
                    steps: 0,
                });
            }
            "write" => {
                let obj: u8 = parts[1].parse().unwrap();
                let field: usize = parts[2].parse().unwrap();
                let value: u8 = parts[3].parse().unwrap();
                self.apps[app_idx].active = Some(ActiveAppReq::Write {
                    obj,
                    field,
                    value,
                    writes_done: 0,
                    seen_objs: 0,
                    steps: 0,
                });
            }
            "new" => {
                self.apps[app_idx].active = Some(ActiveAppReq::New {
                    taken_obj: None,
                    seen_objs: 0,
                    freed_since_seen: 0,
                    steps: 0,
                });
            }
            "drop" => {
                let obj: u8 = parts[1].parse().unwrap();
                if obj != 1 {
                    self.apps[app_idx].held &= !(1u32 << obj);
                }
                self.apps[app_idx].active = Some(ActiveAppReq::Drop {
                    seen_objs: 0,
                    steps: 0,
                });
            }
            "rest" => {
                self.apps[app_idx].active = Some(ActiveAppReq::Rest {
                    seen_objs: 0,
                    steps: 0,
                });
            }
            other => panic!("unexpected explicit request: {other}"),
        }
        self.apps[app_idx].pending_input = Some(line.to_owned());
    }

    fn start_collect(&mut self) -> bool {
        if self.collector.active {
            return false;
        }
        self.collector.active = true;
        self.collector.pending_input = Some("collect".to_owned());
        self.collector.total_steps = 0;
        self.collector.steps_since_pause = 0;
        self.collector.paused_on_last_step = false;
        self.pending_from_curr_collect = self.garbage_mask();
        true
    }

    fn execute_shared_word_op(&mut self, parts: &[&str]) -> Option<String> {
        match parts[0] {
            "load" => {
                if parts.len() != 2 {
                    self.record_violation(Violation::Protocol(format!("bad load: {parts:?}")));
                    return Some("0".to_owned());
                }
                let w: usize = match parts[1].parse() {
                    Ok(v) if v < 128 => v,
                    _ => {
                        self.record_violation(Violation::Protocol(format!("bad word: {parts:?}")));
                        return Some("0".to_owned());
                    }
                };
                Some(self.words[w].to_string())
            }
            "store" => {
                if parts.len() != 3 {
                    self.record_violation(Violation::Protocol(format!("bad store: {parts:?}")));
                    return Some("ok".to_owned());
                }
                let w: usize = match parts[1].parse() {
                    Ok(v) if v < 128 => v,
                    _ => {
                        self.record_violation(Violation::Protocol(format!("bad word: {parts:?}")));
                        return Some("ok".to_owned());
                    }
                };
                let Ok(val) = parts[2].parse::<u32>() else {
                    self.record_violation(Violation::Protocol(format!("bad val: {parts:?}")));
                    return Some("ok".to_owned());
                };
                self.words[w] = val;
                Some("ok".to_owned())
            }
            "cas" => {
                if parts.len() != 4 {
                    self.record_violation(Violation::Protocol(format!("bad cas: {parts:?}")));
                    return Some("0".to_owned());
                }
                let w: usize = match parts[1].parse() {
                    Ok(v) if v < 128 => v,
                    _ => {
                        self.record_violation(Violation::Protocol(format!("bad word: {parts:?}")));
                        return Some("0".to_owned());
                    }
                };
                let old: u32 = parts[2].parse().unwrap_or(0);
                let new: u32 = parts[3].parse().unwrap_or(0);
                let seen = self.words[w];
                if seen == old {
                    self.words[w] = new;
                }
                Some(seen.to_string())
            }
            "add" => {
                if parts.len() != 3 {
                    self.record_violation(Violation::Protocol(format!("bad add: {parts:?}")));
                    return Some("0".to_owned());
                }
                let w: usize = match parts[1].parse() {
                    Ok(v) if v < 128 => v,
                    _ => {
                        self.record_violation(Violation::Protocol(format!("bad word: {parts:?}")));
                        return Some("0".to_owned());
                    }
                };
                let delta: u32 = parts[2].parse().unwrap_or(0);
                let seen = self.words[w];
                self.words[w] = seen.wrapping_add(delta);
                Some(seen.to_string())
            }
            _ => None,
        }
    }

    fn step_app(&mut self, app_idx: usize) -> bool {
        let Some(input) = self.apps[app_idx].pending_input.take() else {
            return false;
        };
        let out = self.apps[app_idx].machine.answer(&input);
        let parts: Vec<&str> = out.split_whitespace().collect();
        if parts.is_empty() {
            self.record_violation(Violation::Protocol("empty app output".to_owned()));
            return true;
        }

        if parts[0] == "done" {
            let req = self.apps[app_idx].active.take();
            match req {
                Some(ActiveAppReq::Read {
                    obj,
                    field,
                    allowed_values,
                    freed_since_seen,
                    ..
                }) => {
                    if parts.len() != 2 {
                        self.record_violation(Violation::Protocol(format!(
                            "read done expects value, got {out}"
                        )));
                        return true;
                    }
                    let got: u8 = match parts[1].parse() {
                        Ok(v) if usize::from(v) <= self.objects => v,
                        _ => {
                            self.record_violation(Violation::Protocol(format!(
                                "bad read result {out}"
                            )));
                            return true;
                        }
                    };
                    if (allowed_values & (1u32 << got)) == 0 {
                        self.record_violation(Violation::R3DishonestRead {
                            app: app_idx,
                            obj,
                            field,
                            got,
                            allowed_mask: allowed_values,
                        });
                    }
                    if got != 0 {
                        if (freed_since_seen & (1u32 << got)) != 0 {
                            self.record_violation(Violation::R1ReadFreed {
                                app: app_idx,
                                obj: got,
                            });
                        }
                        self.apps[app_idx].held |= 1u32 << got;
                    }
                }
                Some(ActiveAppReq::Write { writes_done, .. }) => {
                    if parts.len() != 1 {
                        self.record_violation(Violation::Protocol(format!(
                            "write done expects no args, got {out}"
                        )));
                    }
                    if writes_done != 1 {
                        self.record_violation(Violation::R3WriteCount {
                            app: app_idx,
                            writes_done,
                        });
                    }
                }
                Some(ActiveAppReq::New {
                    taken_obj,
                    freed_since_seen,
                    ..
                }) => {
                    if parts.len() != 2 {
                        self.record_violation(Violation::Protocol(format!(
                            "new done expects obj, got {out}"
                        )));
                        return true;
                    }
                    let got: u8 = match parts[1].parse() {
                        Ok(v) if (1..=self.objects).contains(&usize::from(v)) => v,
                        _ => {
                            self.record_violation(Violation::Protocol(format!(
                                "bad new result {out}"
                            )));
                            return true;
                        }
                    };
                    if taken_obj != Some(got) {
                        self.record_violation(Violation::Protocol(format!(
                            "new returned {got} but took {taken_obj:?}"
                        )));
                    }
                    if (freed_since_seen & (1u32 << got)) != 0 {
                        self.record_violation(Violation::R1NewFreed {
                            app: app_idx,
                            obj: got,
                        });
                    }
                    self.apps[app_idx].held |= 1u32 << got;
                }
                Some(ActiveAppReq::Drop { .. } | ActiveAppReq::Rest { .. }) => {
                    if parts.len() != 1 {
                        self.record_violation(Violation::Protocol(format!(
                            "drop/rest done expects no args, got {out}"
                        )));
                    }
                }
                None => {
                    self.record_violation(Violation::Protocol("done without request".to_owned()));
                }
            }
            return true;
        }

        if let Some(req) = &mut self.apps[app_idx].active {
            let steps = req.bump_steps();
            if steps > self.max_app_steps {
                self.max_app_steps = steps;
            }
            if steps > 40 {
                self.record_violation(Violation::R4AppTooManySteps {
                    app: app_idx,
                    steps,
                });
                return true;
            }
        }

        if let Some(reply) = self.execute_shared_word_op(&parts) {
            self.apps[app_idx].pending_input = Some(reply);
            return true;
        }

        match parts[0] {
            "get" => {
                if parts.len() != 3 {
                    self.record_violation(Violation::Protocol(format!("bad get: {out}")));
                    return true;
                }
                let o: usize = parts[1].parse().unwrap_or(0);
                let f: usize = parts[2].parse().unwrap_or(99);
                if o == 0 || o > self.objects || f > 1 {
                    self.record_violation(Violation::Protocol(format!("oob get: {out}")));
                    return true;
                }
                if self.is_free[o] {
                    self.record_violation(Violation::Protocol(format!("app get on free obj {o}")));
                }
                let val = self.fields[o][f];
                if let Some(req) = &mut self.apps[app_idx].active {
                    req.record_seen(val);
                }
                self.apps[app_idx].pending_input = Some(val.to_string());
            }
            "put" => {
                if parts.len() != 4 {
                    self.record_violation(Violation::Protocol(format!("bad put: {out}")));
                    return true;
                }
                let o: u8 = parts[1].parse().unwrap_or(0);
                let f: usize = parts[2].parse().unwrap_or(99);
                let v: u8 = parts[3].parse().unwrap_or(255);
                if o == 0 || usize::from(o) > self.objects || f > 1 || usize::from(v) > self.objects
                {
                    self.record_violation(Violation::Protocol(format!("oob put: {out}")));
                    return true;
                }
                match &mut self.apps[app_idx].active {
                    Some(ActiveAppReq::Write {
                        obj,
                        field,
                        value,
                        writes_done,
                        ..
                    }) if *obj == o && *field == f && *value == v => {
                        *writes_done += 1;
                        if *writes_done > 1 {
                            let wd = *writes_done;
                            self.record_violation(Violation::R3WriteCount {
                                app: app_idx,
                                writes_done: wd,
                            });
                        }
                    }
                    _ => {
                        self.record_violation(Violation::R3SpuriousFieldChange {
                            actor: format!("app {app_idx} put {o} {f} {v}"),
                        });
                    }
                }
                self.fields[usize::from(o)][f] = v;
                self.notify_field_change(o, f, v);
                self.apps[app_idx].pending_input = Some("ok".to_owned());
            }
            "swap" => {
                if parts.len() != 5 {
                    self.record_violation(Violation::Protocol(format!("bad swap: {out}")));
                    return true;
                }
                let o: u8 = parts[1].parse().unwrap_or(0);
                let f: usize = parts[2].parse().unwrap_or(99);
                let old: u8 = parts[3].parse().unwrap_or(255);
                let new: u8 = parts[4].parse().unwrap_or(255);
                if o == 0
                    || usize::from(o) > self.objects
                    || f > 1
                    || usize::from(new) > self.objects
                {
                    self.record_violation(Violation::Protocol(format!("oob swap: {out}")));
                    return true;
                }
                let seen = self.fields[usize::from(o)][f];
                if let Some(req) = &mut self.apps[app_idx].active {
                    req.record_seen(seen);
                }
                if seen == old {
                    match &mut self.apps[app_idx].active {
                        Some(ActiveAppReq::Write {
                            obj,
                            field,
                            value,
                            writes_done,
                            ..
                        }) if *obj == o && *field == f && *value == new => {
                            *writes_done += 1;
                            if *writes_done > 1 {
                                let wd = *writes_done;
                                self.record_violation(Violation::R3WriteCount {
                                    app: app_idx,
                                    writes_done: wd,
                                });
                            }
                        }
                        _ => {
                            self.record_violation(Violation::R3SpuriousFieldChange {
                                actor: format!("app {app_idx} swap {o} {f} {old} {new}"),
                            });
                        }
                    }
                    self.fields[usize::from(o)][f] = new;
                    self.notify_field_change(o, f, new);
                }
                self.apps[app_idx].pending_input = Some(seen.to_string());
            }
            "take" => {
                if !matches!(self.apps[app_idx].active, Some(ActiveAppReq::New { .. })) {
                    self.record_violation(Violation::Protocol(
                        "take outside new request".to_owned(),
                    ));
                    return true;
                }
                let free_objs: Vec<u8> = (1..=self.objects)
                    .filter(|&o| self.is_free[o])
                    .map(|o| u8::try_from(o).unwrap())
                    .collect();
                if free_objs.is_empty() {
                    self.record_violation(Violation::Protocol(
                        "take called with no free objects".to_owned(),
                    ));
                    return true;
                }
                let chosen = if self.prefer_last_freed
                    && let Some(recent) = self.last_freed
                    && self.is_free[usize::from(recent)]
                {
                    recent
                } else {
                    let c = free_objs[self.take_selector % free_objs.len()];
                    self.take_selector = self.take_selector.wrapping_add(1);
                    c
                };
                self.is_free[usize::from(chosen)] = false;
                self.fields[usize::from(chosen)] = [0, 0];
                if let Some(ActiveAppReq::New { taken_obj, .. }) = &mut self.apps[app_idx].active {
                    *taken_obj = Some(chosen);
                }
                if let Some(req) = &mut self.apps[app_idx].active {
                    req.record_seen(chosen);
                }
                self.apps[app_idx].pending_input = Some(chosen.to_string());
            }
            _ => {
                self.record_violation(Violation::Protocol(format!(
                    "app {app_idx} illegal op: {out}"
                )));
            }
        }
        true
    }

    fn step_collector(&mut self) -> bool {
        let Some(input) = self.collector.pending_input.take() else {
            return false;
        };
        self.collector.paused_on_last_step = false;
        let out = self.collector.machine.answer(&input);
        let parts: Vec<&str> = out.split_whitespace().collect();
        if parts.is_empty() {
            self.record_violation(Violation::Protocol("empty collector output".to_owned()));
            return true;
        }

        if parts[0] == "done" {
            if parts.len() != 1 {
                self.record_violation(Violation::Protocol(format!(
                    "collector done expects no args, got {out}"
                )));
            }
            if self.pending_from_prev_collect != 0 {
                self.record_violation(Violation::R2GarbageNotFreed {
                    mask: self.pending_from_prev_collect,
                });
            }
            self.pending_from_prev_collect = self.pending_from_curr_collect;
            self.pending_from_curr_collect = 0;
            self.collector.active = false;
            return true;
        }

        self.collector.total_steps += 1;
        if self.collector.total_steps > self.max_collect_steps {
            self.max_collect_steps = self.collector.total_steps;
        }
        if self.enforce_r5_total && self.collector.total_steps > 4000 {
            self.record_violation(Violation::R5CollectTooManySteps {
                steps: self.collector.total_steps,
            });
            return true;
        }

        if parts[0] == "pause" {
            if parts.len() != 1 {
                self.record_violation(Violation::Protocol(format!("bad pause: {out}")));
            }
            self.collector.steps_since_pause = 0;
            self.collector.paused_on_last_step = true;
            self.collector.pending_input = Some("ok".to_owned());
            return true;
        }

        self.collector.steps_since_pause += 1;
        if self.collector.steps_since_pause > self.max_collect_no_pause {
            self.max_collect_no_pause = self.collector.steps_since_pause;
        }
        if self.collector.steps_since_pause > 1500 {
            self.record_violation(Violation::R5TooManyStepsWithoutPause {
                steps: self.collector.steps_since_pause,
            });
            return true;
        }

        if let Some(reply) = self.execute_shared_word_op(&parts) {
            self.collector.pending_input = Some(reply);
            return true;
        }

        match parts[0] {
            "get" => {
                if parts.len() != 3 {
                    self.record_violation(Violation::Protocol(format!("bad col get: {out}")));
                    return true;
                }
                let o: usize = parts[1].parse().unwrap_or(0);
                let f: usize = parts[2].parse().unwrap_or(99);
                if o == 0 || o > self.objects || f > 1 {
                    self.record_violation(Violation::Protocol(format!("oob col get: {out}")));
                    return true;
                }
                if self.is_free[o] {
                    self.record_violation(Violation::Protocol(format!(
                        "collector get on free obj {o}"
                    )));
                }
                let val = self.fields[o][f];
                self.collector.pending_input = Some(val.to_string());
            }
            "put" | "swap" => {
                self.record_violation(Violation::R3SpuriousFieldChange {
                    actor: format!("collector {out}"),
                });
                self.collector.pending_input = Some("ok".to_owned());
            }
            "free" => {
                if parts.len() != 2 {
                    self.record_violation(Violation::Protocol(format!("bad free: {out}")));
                    return true;
                }
                let o: u8 = parts[1].parse().unwrap_or(0);
                if o == 0 || usize::from(o) > self.objects {
                    self.record_violation(Violation::Protocol(format!("oob free: {out}")));
                    return true;
                }
                if self.is_free[usize::from(o)] {
                    self.record_violation(Violation::R1FreeAlreadyFree { obj: o });
                } else {
                    let live = self.live_mask();
                    if (live & (1u32 << o)) != 0 {
                        self.record_violation(Violation::R1FreeLive { obj: o });
                    }
                    self.is_free[usize::from(o)] = true;
                    self.last_freed = Some(o);
                    self.fields[usize::from(o)] = [0, 0];
                    self.notify_field_change(o, 0, 0);
                    self.notify_field_change(o, 1, 0);
                    let bit = 1u32 << o;
                    self.pending_from_prev_collect &= !bit;
                    self.pending_from_curr_collect &= !bit;
                    for app in &mut self.apps {
                        if let Some(req) = &mut app.active {
                            req.notify_freed(o);
                        }
                    }
                }
                self.collector.pending_input = Some("ok".to_owned());
            }
            _ => {
                self.record_violation(Violation::Protocol(format!("collector illegal op: {out}")));
            }
        }
        true
    }

    fn run_new(&mut self, app_idx: usize) -> u8 {
        let before = self.apps[app_idx].held;
        self.start_explicit_app_request(app_idx, "new");
        self.finish_app_request(app_idx);
        let diff = self.apps[app_idx].held & !before;
        assert_eq!(diff.count_ones(), 1);
        u8::try_from(diff.trailing_zeros()).unwrap()
    }

    fn finish_app_request(&mut self, app_idx: usize) {
        while self.apps[app_idx].active.is_some() && self.violation.is_none() {
            self.step_app(app_idx);
        }
    }

    fn finish_collect_round_robin(&mut self) {
        let app_count = self.apps.len();
        let mut turn = 0usize;
        while self.collector.active && self.violation.is_none() {
            if turn < app_count {
                if self.apps[turn].active.is_none() {
                    self.start_app_request(turn, AppCmd::Rest);
                }
                self.step_app(turn);
            } else {
                self.step_collector();
            }
            turn = (turn + 1) % (app_count + 1);
        }
        for i in 0..app_count {
            self.finish_app_request(i);
        }
    }
}

struct BuggyCollectorFreeLive {
    initialized: bool,
    step: u8,
}

impl ThreadMachine for BuggyCollectorFreeLive {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.step == 0 {
            self.step = 1;
            "free 1".to_owned()
        } else {
            self.step = 0;
            "done".to_owned()
        }
    }
}

struct BuggyCollectorFreeAlreadyFree {
    initialized: bool,
    step: u8,
}

impl ThreadMachine for BuggyCollectorFreeAlreadyFree {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.step == 0 {
            self.step = 1;
            "free 2".to_owned()
        } else {
            self.step = 0;
            "done".to_owned()
        }
    }
}

struct BuggyCollectorFreeTarget {
    initialized: bool,
    target: u8,
    step: u8,
}

impl ThreadMachine for BuggyCollectorFreeTarget {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.step == 0 {
            self.step = 1;
            format!("free {}", self.target)
        } else {
            self.step = 0;
            "done".to_owned()
        }
    }
}

struct BuggyCollectorNoOp {
    initialized: bool,
}

impl ThreadMachine for BuggyCollectorNoOp {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
        }
        "done".to_owned()
    }
}

struct BuggyCollectorDelayedFree {
    initialized: bool,
    collects: u8,
    freeing: bool,
}

impl ThreadMachine for BuggyCollectorDelayedFree {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.freeing {
            self.freeing = false;
            return "done".to_owned();
        }
        self.collects += 1;
        if self.collects >= 3 {
            self.freeing = true;
            "free 2".to_owned()
        } else {
            "done".to_owned()
        }
    }
}

struct BuggyCollectorMutateField {
    initialized: bool,
    step: u8,
}

impl ThreadMachine for BuggyCollectorMutateField {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.step == 0 {
            self.step = 1;
            "put 1 0 1".to_owned()
        } else {
            self.step = 0;
            "done".to_owned()
        }
    }
}

struct BuggyCollectorSpinNoPause {
    initialized: bool,
    count: u32,
}

impl ThreadMachine for BuggyCollectorSpinNoPause {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.count < 1600 {
            self.count += 1;
            "load 0".to_owned()
        } else {
            self.count = 0;
            "done".to_owned()
        }
    }
}

struct BuggyCollectorTooManySteps {
    initialized: bool,
    count: u32,
}

impl ThreadMachine for BuggyCollectorTooManySteps {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.count < 4050 {
            self.count += 1;
            if self.count.is_multiple_of(10) {
                "pause".to_owned()
            } else {
                "load 0".to_owned()
            }
        } else {
            self.count = 0;
            "done".to_owned()
        }
    }
}

struct BuggyAppDishonestRead {
    initialized: bool,
}

impl ThreadMachine for BuggyAppDishonestRead {
    fn answer(&mut self, line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if line.starts_with("read ") {
            "done 1".to_owned()
        } else {
            "done".to_owned()
        }
    }
}

struct BuggyAppWriteCount {
    initialized: bool,
    puts_to_do: u8,
    pending_put: Option<String>,
    remaining: u8,
}

impl ThreadMachine for BuggyAppWriteCount {
    fn answer(&mut self, line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if let Some(put_cmd) = &self.pending_put {
            if self.remaining > 0 {
                self.remaining -= 1;
                return put_cmd.clone();
            }
            self.pending_put = None;
            return "done".to_owned();
        }
        if let Some(rest) = line.strip_prefix("write ") {
            if self.puts_to_do == 0 {
                return "done".to_owned();
            }
            let cmd = format!("put {rest}");
            self.pending_put = Some(cmd.clone());
            self.remaining = self.puts_to_do - 1;
            return cmd;
        }
        "done".to_owned()
    }
}

struct BuggyAppSpin41 {
    initialized: bool,
    count: u32,
}

impl ThreadMachine for BuggyAppSpin41 {
    fn answer(&mut self, _line: &str) -> String {
        if !self.initialized {
            self.initialized = true;
            return "done".to_owned();
        }
        if self.count < 41 {
            self.count += 1;
            "load 0".to_owned()
        } else {
            self.count = 0;
            "done".to_owned()
        }
    }
}

#[test]
fn planted_bug_r1_free_live_object() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorFreeLive {
        initialized: false,
        step: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);
    world.start_collect();
    world.step_collector();
    assert_eq!(world.violation, Some(Violation::R1FreeLive { obj: 1 }));
}

#[test]
fn planted_bug_r1_free_already_free_object() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorFreeAlreadyFree {
        initialized: false,
        step: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);
    world.start_collect();
    world.step_collector();
    assert_eq!(
        world.violation,
        Some(Violation::R1FreeAlreadyFree { obj: 2 })
    );
}

#[test]
fn planted_bug_r1_read_returns_freed_object() {
    let apps: Vec<Box<dyn ThreadMachine>> =
        vec![Box::new(Machine::new()), Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorFreeTarget {
        initialized: false,
        target: 2,
        step: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "new");
    world.finish_app_request(0);
    world.start_explicit_app_request(0, "write 1 0 2");
    world.finish_app_request(0);
    world.start_explicit_app_request(0, "drop 2");
    world.finish_app_request(0);

    world.start_explicit_app_request(1, "read 1 0");
    world.step_app(1);

    world.start_explicit_app_request(0, "write 1 0 0");
    world.finish_app_request(0);

    world.start_collect();
    world.step_collector();
    world.step_collector();
    assert_eq!(world.violation, None);

    world.finish_app_request(1);
    assert_eq!(
        world.violation,
        Some(Violation::R1ReadFreed { app: 1, obj: 2 })
    );
}

#[test]
fn planted_bug_r1_new_returns_freed_object() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorFreeTarget {
        initialized: false,
        target: 2,
        step: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "new");
    world.step_app(0);

    world.start_collect();
    world.step_collector();
    world.step_collector();
    assert_eq!(world.violation, None);

    world.finish_app_request(0);
    assert_eq!(
        world.violation,
        Some(Violation::R1NewFreed { app: 0, obj: 2 })
    );
}

#[test]
fn planted_bug_r2_leak_garbage() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorNoOp { initialized: false });
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "new");
    world.finish_app_request(0);
    world.start_explicit_app_request(0, "drop 2");
    world.finish_app_request(0);

    world.start_collect();
    world.step_collector();
    assert_eq!(world.violation, None);

    world.start_collect();
    world.step_collector();
    assert_eq!(
        world.violation,
        Some(Violation::R2GarbageNotFreed { mask: 1u32 << 2 })
    );
}

#[test]
fn planted_bug_r2_delayed_three_collects() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorDelayedFree {
        initialized: false,
        collects: 0,
        freeing: false,
    });
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "new");
    world.finish_app_request(0);
    world.start_explicit_app_request(0, "drop 2");
    world.finish_app_request(0);

    world.start_collect();
    world.step_collector();
    assert_eq!(world.violation, None);

    world.start_collect();
    world.step_collector();
    assert_eq!(
        world.violation,
        Some(Violation::R2GarbageNotFreed { mask: 1u32 << 2 })
    );
}

#[test]
fn planted_bug_r3_dishonest_read() {
    let apps: Vec<Box<dyn ThreadMachine>> =
        vec![Box::new(BuggyAppDishonestRead { initialized: false })];
    let col: Box<dyn ThreadMachine> = Box::new(Machine::new());
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "read 1 0");
    world.step_app(0);
    assert_eq!(
        world.violation,
        Some(Violation::R3DishonestRead {
            app: 0,
            obj: 1,
            field: 0,
            got: 1,
            allowed_mask: 1u32 << 0,
        })
    );
}

#[test]
fn planted_bug_r3_write_missing_put() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(BuggyAppWriteCount {
        initialized: false,
        puts_to_do: 0,
        pending_put: None,
        remaining: 0,
    })];
    let col: Box<dyn ThreadMachine> = Box::new(Machine::new());
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "write 1 0 1");
    world.finish_app_request(0);
    assert_eq!(
        world.violation,
        Some(Violation::R3WriteCount {
            app: 0,
            writes_done: 0,
        })
    );
}

#[test]
fn planted_bug_r3_write_double_put() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(BuggyAppWriteCount {
        initialized: false,
        puts_to_do: 2,
        pending_put: None,
        remaining: 0,
    })];
    let col: Box<dyn ThreadMachine> = Box::new(Machine::new());
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "write 1 0 1");
    world.finish_app_request(0);
    assert_eq!(
        world.violation,
        Some(Violation::R3WriteCount {
            app: 0,
            writes_done: 2,
        })
    );
}

#[test]
fn planted_bug_r3_spurious_field_mutation() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorMutateField {
        initialized: false,
        step: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_collect();
    world.step_collector();
    assert!(matches!(
        world.violation,
        Some(Violation::R3SpuriousFieldChange { .. })
    ));
}

#[test]
fn planted_bug_r4_app_spins_over_40_steps() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(BuggyAppSpin41 {
        initialized: false,
        count: 0,
    })];
    let col: Box<dyn ThreadMachine> = Box::new(Machine::new());
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_explicit_app_request(0, "rest");
    world.finish_app_request(0);
    assert_eq!(
        world.violation,
        Some(Violation::R4AppTooManySteps { app: 0, steps: 41 })
    );
}

#[test]
fn planted_bug_r5_collect_over_1500_without_pause() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorSpinNoPause {
        initialized: false,
        count: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);

    world.start_collect();
    while world.collector.active && world.violation.is_none() {
        world.step_collector();
    }
    assert_eq!(
        world.violation,
        Some(Violation::R5TooManyStepsWithoutPause { steps: 1501 })
    );
}

#[test]
fn planted_bug_r5_collect_over_4000_steps() {
    let apps: Vec<Box<dyn ThreadMachine>> = vec![Box::new(Machine::new())];
    let col: Box<dyn ThreadMachine> = Box::new(BuggyCollectorTooManySteps {
        initialized: false,
        count: 0,
    });
    let mut world = World::new_with_machines(4, false, apps, col);
    world.enforce_r5_total = true;

    world.start_collect();
    while world.collector.active && world.violation.is_none() {
        world.step_collector();
    }
    assert_eq!(
        world.violation,
        Some(Violation::R5CollectTooManySteps { steps: 4001 })
    );
}

#[test]
fn real_gc_handles_paused_read_and_tricolor_movement() {
    for one_based in [false, true] {
        let mut world = World::new_solution(2, 6, one_based);
        world.enforce_r5_total = true;

        let obj_a = world.run_new(0);
        let obj_b = world.run_new(0);
        world.start_explicit_app_request(0, &format!("write 1 0 {obj_a}"));
        world.finish_app_request(0);
        world.start_explicit_app_request(0, &format!("write {obj_a} 0 {obj_b}"));
        world.finish_app_request(0);
        world.start_explicit_app_request(0, &format!("drop {obj_a}"));
        world.finish_app_request(0);
        world.start_explicit_app_request(0, &format!("drop {obj_b}"));
        world.finish_app_request(0);

        world.start_explicit_app_request(1, "read 1 0");
        world.step_app(1);

        world.start_explicit_app_request(0, "write 1 0 0");
        world.finish_app_request(0);

        world.start_collect();
        for _ in 0..10 {
            world.step_collector();
        }
        world.start_explicit_app_request(0, "rest");
        world.finish_app_request(0);
        for _ in 0..10 {
            world.step_collector();
        }
        world.finish_app_request(1);
        world.finish_collect_round_robin();

        assert_eq!(world.violation, None);
        assert!(!world.is_free[usize::from(obj_a)]);
        assert!(!world.is_free[usize::from(obj_b)]);

        world.start_explicit_app_request(1, &format!("drop {obj_a}"));
        world.finish_app_request(1);

        world.start_collect();
        world.finish_collect_round_robin();
        world.start_collect();
        world.finish_collect_round_robin();

        assert_eq!(world.violation, None);
        assert!(world.is_free[usize::from(obj_a)]);
        assert!(world.is_free[usize::from(obj_b)]);
    }
}

#[test]
fn real_gc_handles_paused_new_after_take() {
    for one_based in [false, true] {
        let mut world = World::new_solution(2, 5, one_based);
        world.enforce_r5_total = true;

        world.start_explicit_app_request(0, "new");
        world.step_app(0);

        world.start_collect();
        for _ in 0..8 {
            world.step_collector();
        }
        world.start_explicit_app_request(1, "rest");
        world.finish_app_request(1);
        for _ in 0..8 {
            world.step_collector();
        }
        world.finish_app_request(0);
        world.finish_collect_round_robin();

        assert_eq!(world.violation, None);
        let obj = u8::try_from((world.apps[0].held & !(1u32 << 1)).trailing_zeros()).unwrap();
        assert!(!world.is_free[usize::from(obj)]);

        world.start_explicit_app_request(0, &format!("drop {obj}"));
        world.finish_app_request(0);
        world.start_collect();
        world.finish_collect_round_robin();
        assert_eq!(world.violation, None);
        assert!(world.is_free[usize::from(obj)]);
    }
}

#[test]
fn real_gc_reclaims_cycles_and_handles_duplicate_reads_single_drop() {
    let mut world = World::new_solution(1, 6, true);
    world.enforce_r5_total = true;

    let obj_a = world.run_new(0);
    let obj_b = world.run_new(0);
    world.start_explicit_app_request(0, &format!("write {obj_a} 0 {obj_b}"));
    world.finish_app_request(0);
    world.start_explicit_app_request(0, &format!("write {obj_b} 0 {obj_a}"));
    world.finish_app_request(0);
    world.start_explicit_app_request(0, &format!("write 1 0 {obj_a}"));
    world.finish_app_request(0);
    world.start_explicit_app_request(0, "read 1 0");
    world.finish_app_request(0);
    world.start_explicit_app_request(0, "write 1 0 0");
    world.finish_app_request(0);
    world.start_explicit_app_request(0, &format!("drop {obj_a}"));
    world.finish_app_request(0);
    world.start_explicit_app_request(0, &format!("drop {obj_b}"));
    world.finish_app_request(0);

    world.start_collect();
    world.finish_collect_round_robin();
    assert_eq!(world.violation, None);
    assert!(world.is_free[usize::from(obj_a)]);
    assert!(world.is_free[usize::from(obj_b)]);
}

#[test]
fn real_gc_r5_worst_case_4_apps_16_objects_single_app_per_pause() {
    for one_based in [false, true] {
        let mut world = World::new_solution(4, 16, one_based);
        world.enforce_r5_total = true;

        let mut prev = 1u8;
        for _ in 0..14 {
            let obj = world.run_new(0);
            world.start_explicit_app_request(0, &format!("write {prev} 0 {obj}"));
            world.finish_app_request(0);
            if prev != 1 {
                world.start_explicit_app_request(0, &format!("drop {prev}"));
                world.finish_app_request(0);
            }
            prev = obj;
        }
        world.start_explicit_app_request(0, &format!("drop {prev}"));
        world.finish_app_request(0);

        let mut next_app = 0usize;
        let mut cmd_tick = 0u8;
        for _ in 0..5 {
            world.start_collect();
            while world.collector.active && world.violation.is_none() {
                world.step_collector();
                if world.collector.paused_on_last_step {
                    if world.apps[next_app].active.is_none() {
                        let cmd = match cmd_tick % 5 {
                            0 => AppCmd::Read {
                                obj_pick: cmd_tick,
                                field: 0,
                            },
                            1 => AppCmd::Write {
                                obj_pick: cmd_tick,
                                field: 1,
                                val_pick: cmd_tick.wrapping_add(1),
                            },
                            2 => AppCmd::New,
                            3 => AppCmd::Drop { obj_pick: cmd_tick },
                            _ => AppCmd::Read {
                                obj_pick: cmd_tick,
                                field: 1,
                            },
                        };
                        cmd_tick = cmd_tick.wrapping_add(1);
                        world.start_app_request(next_app, cmd);
                    }
                    world.step_app(next_app);
                    next_app = (next_app + 1) % 4;
                }
            }
        }
        assert_eq!(world.violation, None);
        assert!(world.max_collect_steps <= 4000);
        assert!(world.max_collect_no_pause <= 1500);
    }
}

#[test]
fn exhaustive_r4_all_app_requests_bounded_by_6_steps() {
    let slots = [0u8, 1, 2, 3, 4];
    let requests = [
        "read 1 0",
        "read 2 1",
        "write 1 0 0",
        "write 1 0 1",
        "write 1 0 2",
        "new",
        "drop 1",
        "drop 2",
        "rest",
    ];
    let mut max_steps = 0u32;

    for slot in slots {
        let mut init_machine = Machine::new();
        assert_eq!(init_machine.answer(&format!("app {slot} 4 16")), "done");

        let mut visited: HashSet<Machine> = HashSet::new();
        let mut queue: VecDeque<Machine> = VecDeque::new();
        visited.insert(init_machine.clone());
        queue.push_back(init_machine);

        while let Some(base) = queue.pop_front() {
            for &req in &requests {
                let mut stack: Vec<(Machine, String, u32)> =
                    vec![(base.clone(), req.to_owned(), 0)];
                while let Some((mut m, input, steps)) = stack.pop() {
                    let out = m.answer(&input);
                    if out.starts_with("done") {
                        if steps > max_steps {
                            max_steps = steps;
                        }
                        assert!(steps <= 6, "req {req} took {steps} steps");
                        if visited.len() < 400 && visited.insert(m.clone()) {
                            queue.push_back(m);
                        }
                        continue;
                    }
                    let next_steps = steps + 1;
                    assert!(next_steps <= 6, "req {req} exceeded 6 steps");
                    let replies: Vec<&str> = if out.starts_with("load ") || out.starts_with("get ")
                    {
                        vec!["0", "1", "2"]
                    } else if out == "take" {
                        vec!["2", "3"]
                    } else {
                        vec!["ok"]
                    };
                    for r in replies {
                        stack.push((m.clone(), r.to_owned(), next_steps));
                    }
                }
            }
        }
    }
    assert!(max_steps <= 6);
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ModelState {
    words: [u32; 21],
    fields: [[u8; 2]; 5],
    is_free: [bool; 5],
    apps: [Machine; 2],
    app_held: [u32; 2],
    app_step: [u8; 2],
    app_pending: [Option<String>; 2],
    app_seen: [u32; 2],
    app_freed_seen: [u32; 2],
    app_req_steps: [u8; 2],
    collector: Machine,
    col_active: bool,
    col_pending: Option<String>,
    col_done_count: u8,
    garbage_at_c1: u32,
}

fn model_reach(fields: &[[u8; 2]; 5], mut mask: u32) -> u32 {
    loop {
        let before = mask;
        for (o, pair) in fields.iter().enumerate().skip(1) {
            if (mask & (1u32 << o)) != 0 {
                for &c in pair {
                    if c != 0 {
                        mask |= 1u32 << c;
                    }
                }
            }
        }
        if mask == before {
            return mask;
        }
    }
}

fn model_garbage(fields: &[[u8; 2]; 5], is_free: [bool; 5], held: [u32; 2], seen: [u32; 2]) -> u32 {
    let all_roots = (1u32 << 1) | held[0] | held[1] | seen[0] | seen[1];
    let pot_live = model_reach(fields, all_roots);
    let mut g = 0u32;
    for (o, &free) in is_free.iter().enumerate().skip(1) {
        if !free && (pot_live & (1u32 << o)) == 0 {
            g |= 1u32 << o;
        }
    }
    g
}

fn run_exhaustive_model(
    one_based: bool,
    setup_a0: &[&str],
    script_a0: &[&str],
    script_a1: &[&str],
) -> (usize, usize) {
    let mut a0 = Machine::new();
    let mut a1 = Machine::new();
    let mut col = Machine::new();
    let id0 = u8::from(one_based);
    let id1 = id0 + 1;
    assert_eq!(a0.answer(&format!("app {id0} 2 4")), "done");
    assert_eq!(a1.answer(&format!("app {id1} 2 4")), "done");
    assert_eq!(col.answer("collector 2 4"), "done");

    let mut words = [0u32; 21];
    let mut fields = [[0u8; 2]; 5];
    let mut is_free = [false, false, true, true, true];
    let mut app_held = [1u32 << 1, 1u32 << 1];

    let mut next_free = 2u8;
    for &req in setup_a0 {
        let mut inp = req.to_owned();
        if let Some(d) = req.strip_prefix("drop ") {
            let obj: u8 = d.parse().unwrap();
            app_held[0] &= !(1u32 << obj);
        }
        loop {
            let out = a0.answer(&inp);
            let p: Vec<&str> = out.split_whitespace().collect();
            if p[0] == "done" {
                if p.len() == 2 {
                    let v: u8 = p[1].parse().unwrap();
                    if v != 0 {
                        app_held[0] |= 1u32 << v;
                    }
                }
                break;
            }
            inp = match p[0] {
                "take" => {
                    let obj = next_free;
                    next_free += 1;
                    is_free[usize::from(obj)] = false;
                    obj.to_string()
                }
                "put" => {
                    let o: usize = p[1].parse().unwrap();
                    let f: usize = p[2].parse().unwrap();
                    let v: u8 = p[3].parse().unwrap();
                    fields[o][f] = v;
                    "ok".to_owned()
                }
                "load" => {
                    let w: usize = p[1].parse().unwrap();
                    words[w].to_string()
                }
                "store" => {
                    let w: usize = p[1].parse().unwrap();
                    let v: u32 = p[2].parse().unwrap();
                    words[w] = v;
                    "ok".to_owned()
                }
                other => panic!("unexpected setup op {other}"),
            };
        }
    }

    let init_garbage = model_garbage(&fields, is_free, app_held, [0, 0]);
    let init = ModelState {
        words,
        fields,
        is_free,
        apps: [a0, a1],
        app_held,
        app_step: [0, 0],
        app_pending: [None, None],
        app_seen: [0, 0],
        app_freed_seen: [0, 0],
        app_req_steps: [0, 0],
        collector: col,
        col_active: true,
        col_pending: Some("collect".to_owned()),
        col_done_count: 0,
        garbage_at_c1: init_garbage,
    };

    let mut visited: HashSet<ModelState> = HashSet::new();
    let mut queue: VecDeque<ModelState> = VecDeque::new();
    visited.insert(init.clone());
    queue.push_back(init);

    let mut states_checked = 0usize;
    let mut completed_two_collects = 0usize;
    let ack_word_idx = [1 + usize::from(id0) * 4, 1 + usize::from(id1) * 4];

    while let Some(st) = queue.pop_front() {
        states_checked += 1;
        if st.col_done_count == 2 {
            completed_two_collects += 1;
            continue;
        }

        for a_idx in 0..2 {
            let script = if a_idx == 0 { script_a0 } else { script_a1 };
            let needs_ack = st.words[0] != 0
                && st.words[ack_word_idx[a_idx]] != (st.words[0].wrapping_shl(1) | 1);
            if st.app_pending[a_idx].is_none()
                && usize::from(st.app_step[a_idx]) >= script.len()
                && !needs_ack
            {
                continue;
            }

            let mut next = st.clone();
            let input = if let Some(p) = next.app_pending[a_idx].take() {
                p
            } else if usize::from(next.app_step[a_idx]) < script.len() {
                let cmd = script[usize::from(next.app_step[a_idx])];
                next.app_step[a_idx] += 1;
                if cmd == "drop_any" {
                    let non_root = next.app_held[a_idx] & !(1u32 << 1);
                    if non_root == 0 {
                        "rest".to_owned()
                    } else {
                        let obj = u8::try_from(non_root.trailing_zeros()).unwrap();
                        next.app_held[a_idx] &= !(1u32 << obj);
                        format!("drop {obj}")
                    }
                } else if let Some(d) = cmd.strip_prefix("drop ") {
                    let obj: u8 = d.parse().unwrap();
                    if (next.app_held[a_idx] & (1u32 << obj)) == 0 {
                        "rest".to_owned()
                    } else {
                        next.app_held[a_idx] &= !(1u32 << obj);
                        cmd.to_owned()
                    }
                } else if cmd.starts_with("read ") {
                    let p: Vec<&str> = cmd.split_whitespace().collect();
                    let o: u8 = p[1].parse().unwrap();
                    if (next.app_held[a_idx] & (1u32 << o)) == 0 {
                        "rest".to_owned()
                    } else {
                        cmd.to_owned()
                    }
                } else if cmd == "write_1_0_any" {
                    let non_root = next.app_held[a_idx] & !(1u32 << 1);
                    if non_root == 0 {
                        "rest".to_owned()
                    } else {
                        let obj = u8::try_from(non_root.trailing_zeros()).unwrap();
                        format!("write 1 0 {obj}")
                    }
                } else if cmd.starts_with("write ") {
                    let p: Vec<&str> = cmd.split_whitespace().collect();
                    let o: u8 = p[1].parse().unwrap();
                    let v: u8 = p[3].parse().unwrap();
                    if (next.app_held[a_idx] & (1u32 << o)) == 0
                        || (v != 0 && (next.app_held[a_idx] & (1u32 << v)) == 0)
                    {
                        "rest".to_owned()
                    } else {
                        cmd.to_owned()
                    }
                } else if cmd == "new" && !(1..=4).any(|o| next.is_free[o]) {
                    "rest".to_owned()
                } else {
                    cmd.to_owned()
                }
            } else {
                "rest".to_owned()
            };

            let out = next.apps[a_idx].answer(&input);
            let p: Vec<&str> = out.split_whitespace().collect();
            if p[0] == "done" {
                if p.len() == 2 {
                    let v: u8 = p[1].parse().unwrap();
                    if v != 0 {
                        assert_eq!(
                            next.app_freed_seen[a_idx] & (1u32 << v),
                            0,
                            "R1 violation: returned freed object {v}"
                        );
                        next.app_held[a_idx] |= 1u32 << v;
                    }
                }
                next.app_seen[a_idx] = 0;
                next.app_freed_seen[a_idx] = 0;
                next.app_req_steps[a_idx] = 0;
            } else {
                next.app_req_steps[a_idx] += 1;
                assert!(next.app_req_steps[a_idx] <= 40, "R4 violation");
                let reply = match p[0] {
                    "load" => {
                        let w: usize = p[1].parse().unwrap();
                        next.words[w].to_string()
                    }
                    "store" => {
                        let w: usize = p[1].parse().unwrap();
                        let v: u32 = p[2].parse().unwrap();
                        next.words[w] = v;
                        "ok".to_owned()
                    }
                    "get" => {
                        let o: usize = p[1].parse().unwrap();
                        let f: usize = p[2].parse().unwrap();
                        assert!(!next.is_free[o]);
                        let v = next.fields[o][f];
                        if v != 0 {
                            next.app_seen[a_idx] |= 1u32 << v;
                        }
                        v.to_string()
                    }
                    "put" => {
                        let o: usize = p[1].parse().unwrap();
                        let f: usize = p[2].parse().unwrap();
                        let v: u8 = p[3].parse().unwrap();
                        next.fields[o][f] = v;
                        "ok".to_owned()
                    }
                    "take" => {
                        let obj = (1..=4).find(|&o| next.is_free[o]).unwrap();
                        next.is_free[obj] = false;
                        next.fields[obj] = [0, 0];
                        next.app_seen[a_idx] |= 1u32 << obj;
                        obj.to_string()
                    }
                    other => panic!("unexpected app op {other}"),
                };
                next.app_pending[a_idx] = Some(reply);
            }
            if visited.insert(next.clone()) {
                queue.push_back(next);
            }
        }

        if st.col_active {
            let mut next = st.clone();
            let input = next.col_pending.take().unwrap();
            let out = next.collector.answer(&input);
            let p: Vec<&str> = out.split_whitespace().collect();
            if p[0] == "done" {
                next.col_done_count += 1;
                if next.col_done_count == 1 {
                    next.col_pending = Some("collect".to_owned());
                } else {
                    assert_eq!(
                        next.garbage_at_c1, 0,
                        "R2 violation: garbage {:b} survived 2 collects",
                        next.garbage_at_c1
                    );
                    next.col_active = false;
                }
            } else {
                let reply = match p[0] {
                    "load" => {
                        let w: usize = p[1].parse().unwrap();
                        next.words[w].to_string()
                    }
                    "store" => {
                        let w: usize = p[1].parse().unwrap();
                        let v: u32 = p[2].parse().unwrap();
                        next.words[w] = v;
                        "ok".to_owned()
                    }
                    "get" => {
                        let o: usize = p[1].parse().unwrap();
                        let f: usize = p[2].parse().unwrap();
                        assert!(!next.is_free[o]);
                        next.fields[o][f].to_string()
                    }
                    "free" => {
                        let o: usize = p[1].parse().unwrap();
                        assert!(!next.is_free[o], "R1: double free {o}");
                        let live = model_reach(
                            &next.fields,
                            (1u32 << 1) | next.app_held[0] | next.app_held[1],
                        );
                        assert_eq!(live & (1u32 << o), 0, "R1: freed live object {o}");
                        next.is_free[o] = true;
                        next.fields[o] = [0, 0];
                        next.garbage_at_c1 &= !(1u32 << o);
                        for i in 0..2 {
                            if (next.app_seen[i] & (1u32 << o)) != 0 {
                                next.app_freed_seen[i] |= 1u32 << o;
                            }
                        }
                        "ok".to_owned()
                    }
                    "pause" => "ok".to_owned(),
                    other => panic!("unexpected collector op {other}"),
                };
                next.col_pending = Some(reply);
            }
            if visited.insert(next.clone()) {
                queue.push_back(next);
            }
        }
    }

    (states_checked, completed_two_collects)
}

#[test]
fn exhaustive_model_mid_read_overwrite_race() {
    for one_based in [false, true] {
        let (states, done) = run_exhaustive_model(
            one_based,
            &[
                "new",
                "new",
                "write 1 0 2",
                "write 2 0 3",
                "drop 2",
                "drop 3",
            ],
            &["read 1 0", "drop 2"],
            &["write 1 0 0"],
        );
        assert!(states > 100);
        assert!(done > 0);
    }
}

#[test]
fn exhaustive_model_mid_new_and_sweep_reallocate_race() {
    let (states, done) = run_exhaustive_model(
        false,
        &["new", "new", "drop 2", "drop 3"],
        &["new", "write_1_0_any"],
        &["new", "drop_any"],
    );
    assert!(states > 100);
    assert!(done > 0);
}

#[test]
fn real_gc_r5_long_app_stall_respects_pause_limit_and_recovers() {
    let mut world = World::new_solution(3, 8, false);

    let obj = world.run_new(0);
    world.start_explicit_app_request(0, &format!("drop {obj}"));
    world.finish_app_request(0);

    world.start_explicit_app_request(1, "new");
    world.step_app(1);

    world.start_collect();
    for _ in 0..3000 {
        world.step_collector();
        assert_eq!(world.violation, None);
    }
    assert!(world.max_collect_no_pause <= 1500);

    world.finish_app_request(1);
    world.finish_collect_round_robin();
    assert_eq!(world.violation, None);
    assert!(world.is_free[usize::from(obj)]);
}

#[test]
fn exhaustive_model_mid_drop_at_collect_start() {
    for one_based in [false, true] {
        let (states, done) = run_exhaustive_model(
            one_based,
            &["new", "new", "write 2 0 3", "drop 3"],
            &["drop 2"],
            &["new", "drop_any"],
        );
        assert!(states > 100);
        assert!(done > 0);
    }
}

#[test]
fn exhaustive_model_tricolor_pointer_move_race() {
    let (states, done) = run_exhaustive_model(
        true,
        &["new", "new", "write 1 0 2", "write 2 0 3"],
        &["write 1 1 3", "write 2 0 0", "drop 2", "drop 3"],
        &["read 1 1"],
    );
    assert!(states > 100);
    assert!(done > 0);
}

#[derive(Clone, Copy, Debug)]
enum ScheduleStep {
    App {
        app_pick: u8,
        cmd: AppCmd,
        burst: u8,
    },
    Collector {
        burst: u8,
    },
}

fn app_cmd_strategy() -> impl Strategy<Value = AppCmd> {
    prop_oneof![
        (0u8..16, 0usize..2).prop_map(|(obj_pick, field)| AppCmd::Read { obj_pick, field }),
        (0u8..16, 0usize..2, 0u8..16).prop_map(|(obj_pick, field, val_pick)| AppCmd::Write {
            obj_pick,
            field,
            val_pick,
        }),
        Just(AppCmd::New),
        (0u8..16).prop_map(|obj_pick| AppCmd::Drop { obj_pick }),
        Just(AppCmd::Rest),
    ]
}

fn schedule_strategy() -> impl Strategy<Value = Vec<ScheduleStep>> {
    let step = prop_oneof![
        4 => (0u8..4, app_cmd_strategy(), 1u8..=8).prop_map(|(app_pick, cmd, burst)| {
            ScheduleStep::App {
                app_pick,
                cmd,
                burst,
            }
        }),
        2 => (1u8..=12).prop_map(|burst| ScheduleStep::Collector { burst }),
    ];
    prop::collection::vec(step, 20..120)
}

#[derive(Clone, Copy, Debug)]
enum TurnMode {
    RoundRobinAll,
    AllAppsOneStepPerPause,
    SingleAppOneStepPerPause,
}

fn turn_mode_strategy() -> impl Strategy<Value = TurnMode> {
    prop_oneof![
        Just(TurnMode::RoundRobinAll),
        Just(TurnMode::AllAppsOneStepPerPause),
        Just(TurnMode::SingleAppOneStepPerPause),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn prop_random_adversarial_schedules_preserve_r1_r2_r3_r4_r5_pause(
        apps in 1usize..=4,
        objects in 4usize..=16,
        one_based in any::<bool>(),
        prefer_last_freed in any::<bool>(),
        take_seed in 0usize..32,
        steps in schedule_strategy(),
    ) {
        let mut world = World::new_solution(apps, objects, one_based);
        world.take_selector = take_seed;
        world.prefer_last_freed = prefer_last_freed;

        for step in steps {
            if world.violation.is_some() {
                break;
            }
            match step {
                ScheduleStep::App {
                    app_pick,
                    cmd,
                    burst,
                } => {
                    let idx = usize::from(app_pick) % apps;
                    for _ in 0..burst {
                        if world.violation.is_some() {
                            break;
                        }
                        if world.apps[idx].active.is_none() {
                            world.start_app_request(idx, cmd);
                        }
                        world.step_app(idx);
                    }
                }
                ScheduleStep::Collector { burst } => {
                    for _ in 0..burst {
                        if world.violation.is_some() {
                            break;
                        }
                        if !world.collector.active {
                            world.start_collect();
                        }
                        world.step_collector();
                    }
                }
            }
        }

        if world.violation.is_none() {
            if world.collector.active {
                world.finish_collect_round_robin();
            }
            world.start_collect();
            world.finish_collect_round_robin();
            world.start_collect();
            world.finish_collect_round_robin();
        }

        prop_assert_eq!(world.violation, None);
    }

    #[test]
    fn prop_turn_taking_busy_apps_satisfy_r5_and_all_rules(
        apps in 1usize..=4,
        objects in 4usize..=16,
        one_based in any::<bool>(),
        prefer_last_freed in any::<bool>(),
        mode in turn_mode_strategy(),
        cmds in prop::collection::vec(app_cmd_strategy(), 40..120),
        collects in 2usize..=6,
    ) {
        let mut world = World::new_solution(apps, objects, one_based);
        world.enforce_r5_total = true;
        world.prefer_last_freed = prefer_last_freed;
        let mut cmd_cursor = 0usize;

        for _ in 0..collects {
            if world.violation.is_some() {
                break;
            }
            for i in 0..apps {
                if world.apps[i].active.is_none() {
                    let cmd = cmds[cmd_cursor % cmds.len()];
                    cmd_cursor += 1;
                    world.start_app_request(i, cmd);
                }
            }
            world.start_collect();

            match mode {
                TurnMode::RoundRobinAll => {
                    let mut turn = 0usize;
                    while world.collector.active && world.violation.is_none() {
                        if turn < apps {
                            if world.apps[turn].active.is_none() {
                                let cmd = cmds[cmd_cursor % cmds.len()];
                                cmd_cursor += 1;
                                world.start_app_request(turn, cmd);
                            }
                            world.step_app(turn);
                        } else {
                            world.step_collector();
                        }
                        turn = (turn + 1) % (apps + 1);
                    }
                }
                TurnMode::AllAppsOneStepPerPause => {
                    while world.collector.active && world.violation.is_none() {
                        world.step_collector();
                        if world.collector.paused_on_last_step {
                            for i in 0..apps {
                                if world.violation.is_some() {
                                    break;
                                }
                                if world.apps[i].active.is_none() {
                                    let cmd = cmds[cmd_cursor % cmds.len()];
                                    cmd_cursor += 1;
                                    world.start_app_request(i, cmd);
                                }
                                world.step_app(i);
                            }
                        }
                    }
                }
                TurnMode::SingleAppOneStepPerPause => {
                    let mut next_app = 0usize;
                    while world.collector.active && world.violation.is_none() {
                        world.step_collector();
                        if world.collector.paused_on_last_step {
                            if world.apps[next_app].active.is_none() {
                                let cmd = cmds[cmd_cursor % cmds.len()];
                                cmd_cursor += 1;
                                world.start_app_request(next_app, cmd);
                            }
                            world.step_app(next_app);
                            next_app = (next_app + 1) % apps;
                        }
                    }
                }
            }
        }

        prop_assert_eq!(world.violation, None);
        prop_assert!(world.max_app_steps <= 40);
        prop_assert!(world.max_collect_steps <= 4000);
        prop_assert!(world.max_collect_no_pause <= 1500);
    }

    #[test]
    fn prop_sustained_multi_collect_churn_reclaims_all_garbage(
        apps in 1usize..=4,
        objects in 4usize..=16,
        one_based in any::<bool>(),
        cmds in prop::collection::vec(app_cmd_strategy(), 60..140),
    ) {
        let mut world = World::new_solution(apps, objects, one_based);
        world.enforce_r5_total = true;
        world.prefer_last_freed = true;
        let mut cursor = 0usize;

        for round in 0..8usize {
            if world.violation.is_some() {
                break;
            }
            for _ in 0..15 {
                let app_idx = cursor % apps;
                let cmd = cmds[cursor % cmds.len()];
                cursor += 1;
                if world.apps[app_idx].active.is_none() {
                    world.start_app_request(app_idx, cmd);
                }
                world.step_app(app_idx);
                if world.violation.is_some() {
                    break;
                }
            }
            if round.is_multiple_of(2) {
                world.start_collect();
                world.finish_collect_round_robin();
            }
        }

        if world.violation.is_none() {
            for i in 0..apps {
                world.finish_app_request(i);
            }
            for i in 0..apps {
                for o in world.held_list(i) {
                    if o != 1 {
                        world.start_explicit_app_request(i, &format!("drop {o}"));
                        world.finish_app_request(i);
                    }
                }
            }
            world.start_explicit_app_request(0, "write 1 0 0");
            world.finish_app_request(0);
            world.start_explicit_app_request(0, "write 1 1 0");
            world.finish_app_request(0);

            world.start_collect();
            world.finish_collect_round_robin();
            world.start_collect();
            world.finish_collect_round_robin();
            prop_assert_eq!(world.free_count(), objects - 1);
        }

        prop_assert_eq!(world.violation, None);
    }
}

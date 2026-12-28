use std::collections::BTreeMap;

use proptest::prelude::*;
use solution::Machine;

type InodeId = u64;

#[derive(Clone, Debug)]
enum DirOp {
    Create(String, InodeId),
    Rename(String, String),
    Unlink(String),
}

#[derive(Clone, Debug)]
struct Inode {
    durable_blocks: BTreeMap<usize, [u8; 4]>,
    durable_len: usize,
    current_blocks: BTreeMap<usize, [u8; 4]>,
    current_len: usize,
    block_versions: BTreeMap<usize, Vec<[u8; 4]>>,
    min_len_since_sync: usize,
    max_len_since_sync: usize,
}

impl Inode {
    fn new() -> Self {
        Self {
            durable_blocks: BTreeMap::new(),
            durable_len: 0,
            current_blocks: BTreeMap::new(),
            current_len: 0,
            block_versions: BTreeMap::new(),
            min_len_since_sync: 0,
            max_len_since_sync: 0,
        }
    }

    fn read_all(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.current_len];
        for (&block_idx, block) in &self.current_blocks {
            let start = block_idx * 4;
            if start >= self.current_len {
                continue;
            }
            let end = (start + 4).min(self.current_len);
            let len = end - start;
            out[start..end].copy_from_slice(&block[..len]);
        }
        out
    }

    fn write(&mut self, offset: usize, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let end = offset + data.len();
        if end > self.current_len {
            self.current_len = end;
            self.max_len_since_sync = self.max_len_since_sync.max(self.current_len);
        }
        let first_block = offset / 4;
        let last_block = (end - 1) / 4;
        for b in first_block..=last_block {
            let mut block = self.current_blocks.get(&b).copied().unwrap_or([0u8; 4]);
            let b_start = b * 4;
            for (i, slot) in block.iter_mut().enumerate() {
                let pos = b_start + i;
                if pos >= offset && pos < end {
                    *slot = data[pos - offset];
                }
            }
            self.current_blocks.insert(b, block);
            self.block_versions.entry(b).or_default().push(block);
        }
    }

    fn trunc(&mut self, new_len: usize) {
        if new_len < self.current_len {
            let keep_blocks = new_len.div_ceil(4);
            let to_remove: Vec<usize> = self
                .current_blocks
                .keys()
                .copied()
                .filter(|&b| b >= keep_blocks)
                .collect();
            for b in to_remove {
                self.current_blocks.remove(&b);
                self.block_versions.entry(b).or_default().push([0u8; 4]);
            }
            if !new_len.is_multiple_of(4) {
                let partial_b = new_len / 4;
                if let Some(mut block) = self.current_blocks.get(&partial_b).copied() {
                    let rem = new_len % 4;
                    for slot in block.iter_mut().skip(rem) {
                        *slot = 0;
                    }
                    self.current_blocks.insert(partial_b, block);
                    self.block_versions
                        .entry(partial_b)
                        .or_default()
                        .push(block);
                }
            }
        }
        self.current_len = new_len;
        self.min_len_since_sync = self.min_len_since_sync.min(new_len);
        self.max_len_since_sync = self.max_len_since_sync.max(new_len);
    }

    fn sync(&mut self) {
        self.durable_blocks = self.current_blocks.clone();
        self.durable_len = self.current_len;
        self.block_versions.clear();
        self.min_len_since_sync = self.current_len;
        self.max_len_since_sync = self.current_len;
    }

    fn crash(&mut self, rng: &mut SimpleRng) {
        let len_span = self.max_len_since_sync - self.min_len_since_sync + 1;
        let new_len = self.min_len_since_sync + rng.next_usize(len_span);
        let mut chosen = self.durable_blocks.clone();
        for (&b, versions) in &self.block_versions {
            let durable = self.durable_blocks.get(&b).copied().unwrap_or([0u8; 4]);
            let choice = rng.next_usize(versions.len() + 1);
            let picked = if choice == 0 {
                durable
            } else {
                versions[choice - 1]
            };
            if picked == [0u8; 4] {
                chosen.remove(&b);
            } else {
                chosen.insert(b, picked);
            }
        }
        let keep_blocks = new_len.div_ceil(4);
        chosen.retain(|&b, _| b < keep_blocks);
        if !new_len.is_multiple_of(4) {
            let partial_b = new_len / 4;
            if let Some(block) = chosen.get_mut(&partial_b) {
                let rem = new_len % 4;
                for slot in block.iter_mut().skip(rem) {
                    *slot = 0;
                }
            }
        }
        self.durable_blocks = chosen.clone();
        self.current_blocks = chosen;
        self.durable_len = new_len;
        self.current_len = new_len;
        self.block_versions.clear();
        self.min_len_since_sync = new_len;
        self.max_len_since_sync = new_len;
    }
}

#[derive(Clone, Debug)]
struct SimpleRng(u64);

impl SimpleRng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        usize::try_from(self.next_u64() % u64::try_from(bound).unwrap()).unwrap()
    }
}

#[derive(Clone, Debug)]
struct Disk {
    next_inode: InodeId,
    inodes: BTreeMap<InodeId, Inode>,
    durable_dir: BTreeMap<String, InodeId>,
    current_dir: BTreeMap<String, InodeId>,
    pending_dir_ops: Vec<DirOp>,
    bytes_written: usize,
}

impl Disk {
    fn new() -> Self {
        Self {
            next_inode: 1,
            inodes: BTreeMap::new(),
            durable_dir: BTreeMap::new(),
            current_dir: BTreeMap::new(),
            pending_dir_ops: Vec::new(),
            bytes_written: 0,
        }
    }

    fn total_bytes(&self) -> usize {
        self.current_dir
            .values()
            .map(|id| self.inodes.get(id).map_or(0, |ino| ino.current_len))
            .sum()
    }

    fn exec(&mut self, cmd: &str) -> String {
        let mut parts = cmd.split(' ');
        match parts.next().unwrap() {
            "read" => {
                let name = parts.next().unwrap();
                match self.current_dir.get(name) {
                    None => "none".to_owned(),
                    Some(id) => {
                        let data = self.inodes[id].read_all();
                        if data.is_empty() {
                            "data -".to_owned()
                        } else {
                            format!("data {}", encode_hex(&data))
                        }
                    }
                }
            }
            "write" => {
                let name = parts.next().unwrap().to_owned();
                let offset: usize = parts.next().unwrap().parse().unwrap();
                let data = decode_hex(parts.next().unwrap());
                self.bytes_written += data.len();
                let id = if let Some(&id) = self.current_dir.get(&name) {
                    id
                } else {
                    let id = self.next_inode;
                    self.next_inode += 1;
                    self.inodes.insert(id, Inode::new());
                    self.current_dir.insert(name.clone(), id);
                    self.pending_dir_ops.push(DirOp::Create(name, id));
                    id
                };
                self.inodes.get_mut(&id).unwrap().write(offset, &data);
                "ok".to_owned()
            }
            "trunc" => {
                let name = parts.next().unwrap().to_owned();
                let len: usize = parts.next().unwrap().parse().unwrap();
                let id = if let Some(&id) = self.current_dir.get(&name) {
                    id
                } else {
                    let id = self.next_inode;
                    self.next_inode += 1;
                    self.inodes.insert(id, Inode::new());
                    self.current_dir.insert(name.clone(), id);
                    self.pending_dir_ops.push(DirOp::Create(name, id));
                    id
                };
                self.inodes.get_mut(&id).unwrap().trunc(len);
                "ok".to_owned()
            }
            "sync" => {
                let name = parts.next().unwrap();
                if let Some(&id) = self.current_dir.get(name) {
                    self.inodes.get_mut(&id).unwrap().sync();
                }
                "ok".to_owned()
            }
            "rename" => {
                let from = parts.next().unwrap().to_owned();
                let to = parts.next().unwrap().to_owned();
                let id = self
                    .current_dir
                    .remove(&from)
                    .expect("rename source must exist");
                self.current_dir.insert(to.clone(), id);
                self.pending_dir_ops.push(DirOp::Rename(from, to));
                "ok".to_owned()
            }
            "unlink" => {
                let name = parts.next().unwrap().to_owned();
                self.current_dir
                    .remove(&name)
                    .expect("unlink target must exist");
                self.pending_dir_ops.push(DirOp::Unlink(name));
                "ok".to_owned()
            }
            "syncdir" => {
                self.durable_dir = self.current_dir.clone();
                self.pending_dir_ops.clear();
                "ok".to_owned()
            }
            other => panic!("unexpected disk command: {other}"),
        }
    }

    fn power_loss(&mut self, rng: &mut SimpleRng) {
        let keep = rng.next_usize(self.pending_dir_ops.len() + 1);
        let mut dir = self.durable_dir.clone();
        for op in self.pending_dir_ops.iter().take(keep) {
            match op {
                DirOp::Create(name, id) => {
                    dir.insert(name.clone(), *id);
                }
                DirOp::Rename(from, to) => {
                    if let Some(id) = dir.remove(from) {
                        dir.insert(to.clone(), id);
                    }
                }
                DirOp::Unlink(name) => {
                    dir.remove(name);
                }
            }
        }
        self.durable_dir = dir.clone();
        self.current_dir = dir;
        self.pending_dir_ops.clear();
        let live_ids: Vec<InodeId> = self.current_dir.values().copied().collect();
        for id in live_ids {
            if let Some(ino) = self.inodes.get_mut(&id) {
                ino.crash(rng);
            }
        }
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn decode_hex(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = u8::from_str_radix(std::str::from_utf8(&pair[0..1]).unwrap(), 16).unwrap();
        let lo = u8::from_str_radix(std::str::from_utf8(&pair[1..2]).unwrap(), 16).unwrap();
        out.push((hi << 4) | lo);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    SkipSyncOnWrite,
    SplitBatch,
    CorruptGet,
    SkipSyncOnOpen,
    BloatSpace,
    BloatWrites,
    TooManyDiskOps,
}

#[derive(Clone, Debug)]
struct FaultyMachine {
    inner: Machine,
    fault: Fault,
    in_open: bool,
    extra_ops: usize,
    pending_split: Option<String>,
}

impl FaultyMachine {
    fn new(fault: Fault) -> Self {
        Self {
            inner: Machine::new(),
            fault,
            in_open: false,
            extra_ops: 0,
            pending_split: None,
        }
    }

    fn answer(&mut self, line: &str) -> String {
        if line == "open" {
            self.in_open = true;
        }
        if self.fault == Fault::TooManyDiskOps && line != "open" && self.extra_ops < 205 {
            self.extra_ops += 1;
            return "read wal".to_owned();
        }
        if self.fault == Fault::BloatSpace && line == "open" {
            self.extra_ops = 1;
            return format!("write bloat 0 {}", encode_hex(&vec![0xAA; 5000]));
        }
        if self.fault == Fault::BloatSpace && self.extra_ops == 1 {
            self.extra_ops = 0;
            return self.inner.answer("open");
        }
        if self.fault == Fault::BloatWrites && line.starts_with("put ") {
            self.extra_ops = 1;
            self.pending_split = Some(line.to_owned());
            return format!("write pad 0 {}", encode_hex(&[0x55; 200]));
        }
        if self.fault == Fault::BloatWrites && self.extra_ops == 1 {
            self.extra_ops = 0;
            let req = self.pending_split.take().unwrap();
            return self.inner.answer(&req);
        }
        if self.fault == Fault::SplitBatch
            && let Some(rest) = line.strip_prefix("batch 2 ")
        {
            let parts: Vec<&str> = rest.split(' ').collect();
            let first = format!("put {} {}", parts[0], parts[1]);
            let second = format!("put {} {}", parts[2], parts[3]);
            self.pending_split = Some(second);
            return self.inner.answer(&first);
        }
        let mut resp = self.inner.answer(line);
        if self.fault == Fault::SplitBatch
            && resp == "reply ok"
            && let Some(second) = self.pending_split.take()
        {
            return self.inner.answer(&second);
        }
        if self.fault == Fault::SkipSyncOnWrite && !self.in_open && resp == "sync wal" {
            resp = self.inner.answer("ok");
        }
        if self.fault == Fault::SkipSyncOnOpen && resp == "reply ready" {
            self.extra_ops = 1;
            return "write wal 8 0601116b307630deadbeef".to_owned();
        }
        if self.fault == Fault::SkipSyncOnOpen && self.extra_ops == 1 {
            self.extra_ops = 0;
            self.in_open = false;
            return "reply ready".to_owned();
        }
        if resp == "reply ready" {
            self.in_open = false;
        }
        if self.fault == Fault::CorruptGet && resp.starts_with("reply val ") {
            return "reply none".to_owned();
        }
        resp
    }
}

#[derive(Clone, Debug)]
enum Action {
    Put(String, String),
    Del(String),
    Batch(Vec<(String, Option<String>)>),
    Get(String),
    CrashAfterOp(usize, u64),
    CrashDuringOpen(usize, u64),
    CheckStable(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Violation {
    R1Durable,
    R2AllOrNothing,
    R3CorrectAnswers,
    R4Stable,
    R5BoundedSpace(usize),
    R6BoundedWriting(usize, usize),
    R7TooManyDiskOps(usize),
}

struct World {
    disk: Disk,
    machine: FaultyMachine,
    fault: Fault,
    model: BTreeMap<String, String>,
    known_keys: Vec<String>,
}

impl World {
    fn new(fault: Fault) -> Self {
        Self {
            disk: Disk::new(),
            machine: FaultyMachine::new(fault),
            fault,
            model: BTreeMap::new(),
            known_keys: Vec::new(),
        }
    }

    fn run_open(&mut self) -> Result<(), Violation> {
        let mut input = "open".to_owned();
        let mut ops = 0usize;
        loop {
            let out = self.machine.answer(&input);
            if out == "reply ready" {
                if self.disk.total_bytes() > 4096 {
                    return Err(Violation::R5BoundedSpace(self.disk.total_bytes()));
                }
                return Ok(());
            }
            ops += 1;
            if ops > 200 {
                return Err(Violation::R7TooManyDiskOps(ops));
            }
            input = self.disk.exec(&out);
        }
    }

    fn run_request_until_reply(&mut self, req: &str) -> Result<String, Violation> {
        let mut input = req.to_owned();
        let mut ops = 0usize;
        loop {
            let out = self.machine.answer(&input);
            if out.starts_with("reply ") {
                if self.disk.total_bytes() > 4096 {
                    return Err(Violation::R5BoundedSpace(self.disk.total_bytes()));
                }
                return Ok(out);
            }
            ops += 1;
            if ops > 200 {
                return Err(Violation::R7TooManyDiskOps(ops));
            }
            input = self.disk.exec(&out);
        }
    }

    fn read_all_state(&mut self) -> Result<BTreeMap<String, String>, Violation> {
        let mut state = BTreeMap::new();
        for k in &self.known_keys.clone() {
            let reply = self.run_request_until_reply(&format!("get {k}"))?;
            if let Some(val) = reply.strip_prefix("reply val ") {
                state.insert(k.clone(), val.to_owned());
            } else if reply != "reply none" {
                return Err(Violation::R3CorrectAnswers);
            }
        }
        Ok(state)
    }

    fn apply_action(&mut self, action: &Action) -> Result<(), Violation> {
        match action {
            Action::Put(k, v) => {
                if !self.known_keys.contains(k) {
                    if self.model.len() >= 20 {
                        return Ok(());
                    }
                    self.known_keys.push(k.clone());
                }
                let reply = self.run_request_until_reply(&format!("put {k} {v}"))?;
                if reply != "reply ok" {
                    return Err(Violation::R3CorrectAnswers);
                }
                self.model.insert(k.clone(), v.clone());
            }
            Action::Del(k) => {
                let reply = self.run_request_until_reply(&format!("del {k}"))?;
                if reply != "reply ok" {
                    return Err(Violation::R3CorrectAnswers);
                }
                self.model.remove(k);
            }
            Action::Batch(pairs) => {
                let mut new_model = self.model.clone();
                let mut filtered = Vec::new();
                for (k, v) in pairs {
                    if let Some(val) = v {
                        if !new_model.contains_key(k) && new_model.len() >= 20 {
                            continue;
                        }
                        new_model.insert(k.clone(), val.clone());
                        if !self.known_keys.contains(k) {
                            self.known_keys.push(k.clone());
                        }
                        filtered.push((k.clone(), Some(val.clone())));
                    } else {
                        new_model.remove(k);
                        filtered.push((k.clone(), None));
                    }
                }
                if filtered.is_empty() {
                    return Ok(());
                }
                let req = format_batch(&filtered);
                let reply = self.run_request_until_reply(&req)?;
                if reply != "reply ok" {
                    return Err(Violation::R3CorrectAnswers);
                }
                self.model = new_model;
            }
            Action::Get(k) => {
                let reply = self.run_request_until_reply(&format!("get {k}"))?;
                let expected = match self.model.get(k) {
                    Some(v) => format!("reply val {v}"),
                    None => "reply none".to_owned(),
                };
                if reply != expected {
                    return Err(Violation::R3CorrectAnswers);
                }
            }
            Action::CrashAfterOp(steps, seed) => {
                let mut rng = SimpleRng::new(*seed);
                let pre = self.model.clone();
                let mut post = pre.clone();
                let mut req_pairs = Vec::new();
                for idx in 0..2 {
                    let k = format!("k{idx}");
                    let v = format!("v{}", rng.next_usize(1000));
                    if !post.contains_key(&k) && post.len() >= 20 {
                        continue;
                    }
                    if !self.known_keys.contains(&k) {
                        self.known_keys.push(k.clone());
                    }
                    post.insert(k.clone(), v.clone());
                    req_pairs.push((k, Some(v)));
                }
                if req_pairs.is_empty() {
                    return Ok(());
                }
                let req = format_batch(&req_pairs);
                let mut input = req;
                let mut answered = false;
                for _ in 0..*steps {
                    let out = self.machine.answer(&input);
                    if out == "reply ok" {
                        answered = true;
                        break;
                    }
                    input = self.disk.exec(&out);
                }
                self.disk.power_loss(&mut rng);
                self.machine = FaultyMachine::new(self.fault);
                self.run_open()?;
                let recovered = self.read_all_state()?;
                if answered {
                    if recovered != post {
                        return Err(Violation::R1Durable);
                    }
                    self.model = post;
                } else if recovered == pre {
                    self.model = pre;
                } else if recovered == post {
                    self.model = post;
                } else {
                    return Err(Violation::R2AllOrNothing);
                }
            }
            Action::CrashDuringOpen(steps, seed) => {
                let mut rng = SimpleRng::new(*seed);
                self.disk.power_loss(&mut rng);
                self.machine = FaultyMachine::new(self.fault);
                let mut input = "open".to_owned();
                for _ in 0..*steps {
                    let out = self.machine.answer(&input);
                    if out == "reply ready" {
                        break;
                    }
                    input = self.disk.exec(&out);
                }
                self.disk.power_loss(&mut rng);
                self.machine = FaultyMachine::new(self.fault);
                self.run_open()?;
                let recovered = self.read_all_state()?;
                if recovered != self.model {
                    return Err(Violation::R1Durable);
                }
            }
            Action::CheckStable(seed) => {
                let mut rng = SimpleRng::new(*seed);
                self.disk.power_loss(&mut rng);
                self.machine = FaultyMachine::new(self.fault);
                self.run_open()?;
                let first = self.read_all_state()?;
                self.disk.power_loss(&mut rng);
                self.machine = FaultyMachine::new(self.fault);
                self.run_open()?;
                let second = self.read_all_state()?;
                if first != second {
                    return Err(Violation::R4Stable);
                }
                if first != self.model {
                    return Err(Violation::R1Durable);
                }
            }
        }
        Ok(())
    }
}

fn format_batch(pairs: &[(String, Option<String>)]) -> String {
    let mut s = format!("batch {}", pairs.len());
    for (k, v) in pairs {
        s.push(' ');
        s.push_str(k);
        s.push(' ');
        match v {
            Some(val) => s.push_str(val),
            None => s.push('-'),
        }
    }
    s
}

fn key_strategy() -> impl Strategy<Value = String> {
    (0usize..20).prop_map(|i| format!("k{i}"))
}

fn val_strategy() -> impl Strategy<Value = String> {
    (0usize..1000).prop_map(|i| format!("v{i}"))
}

fn action_strategy() -> impl Strategy<Value = Action> {
    prop_oneof![
        4 => (key_strategy(), val_strategy()).prop_map(|(k, v)| Action::Put(k, v)),
        2 => key_strategy().prop_map(Action::Del),
        3 => prop::collection::btree_map(
            key_strategy(),
            prop_oneof![Just(None), val_strategy().prop_map(Some)],
            1..=6,
        )
        .prop_map(|m| Action::Batch(m.into_iter().collect())),
        3 => key_strategy().prop_map(Action::Get),
        3 => (0usize..12, any::<u64>()).prop_map(|(s, seed)| Action::CrashAfterOp(s, seed)),
        2 => (0usize..10, any::<u64>()).prop_map(|(s, seed)| Action::CrashDuringOpen(s, seed)),
        2 => any::<u64>().prop_map(Action::CheckStable),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_schedules_and_crashes_obey_all_rules(
        actions in prop::collection::vec(action_strategy(), 1..40)
    ) {
        let mut world = World::new(Fault::None);
        prop_assert_eq!(world.run_open(), Ok(()));
        for action in &actions {
            prop_assert_eq!(world.apply_action(action), Ok(()));
        }
    }
}

#[test]
fn r6_bounded_writing_over_500_max_batches() {
    let mut world = World::new(Fault::None);
    assert_eq!(world.run_open(), Ok(()));
    let start_bytes = world.disk.bytes_written;
    for i in 0..500usize {
        let mut pairs = Vec::new();
        for j in 0..6usize {
            let k = format!("key{:05}", (i * 6 + j) % 20);
            let v = format!("val{:05}", i * 6 + j);
            pairs.push((k, Some(v)));
        }
        assert_eq!(world.apply_action(&Action::Batch(pairs)), Ok(()));
    }
    let written = world.disk.bytes_written - start_bytes;
    assert!(
        written <= 500 * 128,
        "wrote {written} bytes over 500 max batches (limit {})",
        500 * 128
    );
}

#[test]
fn planted_bug_breaks_r1_durable() {
    let mut caught = false;
    for seed in 0..50u64 {
        let mut world = World::new(Fault::SkipSyncOnWrite);
        let _ = world.run_open();
        let res = world.apply_action(&Action::CrashAfterOp(10, seed));
        if res == Err(Violation::R1Durable) {
            caught = true;
            break;
        }
    }
    assert!(caught, "R1 check failed to catch SkipSyncOnWrite");
}

#[test]
fn planted_bug_breaks_r2_all_or_nothing() {
    let mut caught = false;
    for seed in 0..50u64 {
        let mut world = World::new(Fault::SplitBatch);
        let _ = world.run_open();
        let res = world.apply_action(&Action::CrashAfterOp(2, seed));
        if res == Err(Violation::R2AllOrNothing) {
            caught = true;
            break;
        }
    }
    assert!(caught, "R2 check failed to catch SplitBatch");
}

#[test]
fn planted_bug_breaks_r3_correct_answers() {
    let mut world = World::new(Fault::CorruptGet);
    assert_eq!(world.run_open(), Ok(()));
    assert_eq!(
        world.apply_action(&Action::Put("k0".to_owned(), "v0".to_owned())),
        Ok(())
    );
    assert_eq!(
        world.apply_action(&Action::Get("k0".to_owned())),
        Err(Violation::R3CorrectAnswers)
    );
}

#[test]
fn planted_bug_breaks_r4_stable() {
    let mut caught = false;
    for seed in 0..50u64 {
        let mut world = World::new(Fault::SkipSyncOnOpen);
        let _ = world.run_open();
        let _ = world.apply_action(&Action::Put("k0".to_owned(), "v0".to_owned()));
        let res = world.apply_action(&Action::CheckStable(seed));
        if res == Err(Violation::R4Stable) || res == Err(Violation::R1Durable) {
            caught = true;
            break;
        }
    }
    assert!(caught, "R4 check failed to catch SkipSyncOnOpen");
}

#[test]
fn planted_bug_breaks_r5_bounded_space() {
    let mut world = World::new(Fault::BloatSpace);
    assert!(matches!(
        world.run_open(),
        Err(Violation::R5BoundedSpace(_))
    ));
}

#[test]
fn planted_bug_breaks_r6_bounded_writing() {
    let mut world = World::new(Fault::BloatWrites);
    assert_eq!(world.run_open(), Ok(()));
    let start_bytes = world.disk.bytes_written;
    for i in 0..500usize {
        let k = format!("k{}", i % 20);
        let v = format!("v{i}");
        assert_eq!(world.apply_action(&Action::Put(k, v)), Ok(()));
    }
    let written = world.disk.bytes_written - start_bytes;
    let res: Result<(), Violation> = if written > 500 * 128 {
        Err(Violation::R6BoundedWriting(written, 500 * 128))
    } else {
        Ok(())
    };
    assert!(matches!(res, Err(Violation::R6BoundedWriting(_, _))));
}

#[test]
fn planted_bug_breaks_r7_too_many_disk_ops() {
    let mut world = World::new(Fault::TooManyDiskOps);
    assert!(matches!(
        world.run_open(),
        Err(Violation::R7TooManyDiskOps(_))
    ));
}

use std::collections::BTreeMap;

use proptest::prelude::*;
use solution::Machine;

#[derive(Clone, Debug)]
struct Inode {
    synced: Vec<u8>,
    current: Vec<u8>,
    block_versions: BTreeMap<usize, Vec<[u8; 4]>>,
    min_len: usize,
    max_len: usize,
}

impl Inode {
    fn new_empty() -> Self {
        Self {
            synced: Vec::new(),
            current: Vec::new(),
            block_versions: BTreeMap::new(),
            min_len: 0,
            max_len: 0,
        }
    }

    fn record_block(&mut self, block_idx: usize, block: [u8; 4]) {
        let versions = self.block_versions.entry(block_idx).or_default();
        if !versions.contains(&block) {
            versions.push(block);
        }
    }

    fn read_block(buf: &[u8], block_idx: usize) -> [u8; 4] {
        let mut out = [0u8; 4];
        let base = block_idx * 4;
        for (i, slot) in out.iter_mut().enumerate() {
            if let Some(&b) = buf.get(base + i) {
                *slot = b;
            }
        }
        out
    }

    fn write(&mut self, offset: usize, data: &[u8]) {
        let end = offset.saturating_add(data.len());
        if end > self.current.len() {
            self.current.resize(end, 0);
        }
        let first_block = offset / 4;
        let last_block = if data.is_empty() {
            first_block
        } else {
            (end.saturating_sub(1)) / 4
        };
        for b in first_block..=last_block {
            let old = Self::read_block(&self.current, b);
            self.record_block(b, old);
        }
        if let Some(slice) = self.current.get_mut(offset..end) {
            slice.copy_from_slice(data);
        }
        for b in first_block..=last_block {
            let new = Self::read_block(&self.current, b);
            self.record_block(b, new);
        }
        self.min_len = self.min_len.min(self.current.len());
        self.max_len = self.max_len.max(self.current.len());
    }

    fn trunc(&mut self, length: usize) {
        let old_len = self.current.len();
        if length < old_len {
            let first = length / 4;
            let last = (old_len.saturating_sub(1)) / 4;
            for b in first..=last {
                let old = Self::read_block(&self.current, b);
                self.record_block(b, old);
            }
            self.current.truncate(length);
            for b in first..=last {
                let new = Self::read_block(&self.current, b);
                self.record_block(b, new);
            }
        } else if length > old_len {
            self.current.resize(length, 0);
        }
        self.min_len = self.min_len.min(self.current.len());
        self.max_len = self.max_len.max(self.current.len());
    }

    fn sync(&mut self) {
        self.synced = self.current.clone();
        self.block_versions.clear();
        self.min_len = self.current.len();
        self.max_len = self.current.len();
    }

    fn crash(&mut self, seed: &mut u64, mode: CrashMode) {
        let new_len = match mode {
            CrashMode::Mix => {
                let span = self.max_len.saturating_sub(self.min_len).saturating_add(1);
                let pick = next_usize(seed, span);
                self.min_len.saturating_add(pick)
            }
        };
        let mut crashed = self.synced.clone();
        let max_blocks = new_len.div_ceil(4);
        crashed.resize(max_blocks * 4, 0);
        for (&block_idx, versions) in &self.block_versions {
            if block_idx >= max_blocks {
                continue;
            }
            let chosen = match mode {
                CrashMode::Mix => {
                    if versions.is_empty() {
                        None
                    } else {
                        let pick = next_usize(seed, versions.len());
                        versions.get(pick).copied()
                    }
                }
            };
            if let Some(bytes) = chosen {
                let base = block_idx * 4;
                if let Some(slot) = crashed.get_mut(base..base + 4) {
                    slot.copy_from_slice(&bytes);
                }
            }
        }
        crashed.truncate(new_len);
        self.synced = crashed.clone();
        self.current = crashed;
        self.block_versions.clear();
        self.min_len = new_len;
        self.max_len = new_len;
    }
}

#[derive(Clone, Copy, Debug)]
enum CrashMode {
    Mix,
}

#[derive(Clone, Debug)]
enum DirEvent {
    Create {
        name: String,
        inode: usize,
    },
    Rename {
        from: String,
        to: String,
        inode: usize,
    },
    Unlink {
        name: String,
    },
}

#[derive(Clone, Debug)]
struct Disk {
    inodes: Vec<Inode>,
    durable_dir: BTreeMap<String, usize>,
    live_dir: BTreeMap<String, usize>,
    dir_log: Vec<DirEvent>,
    bytes_written: usize,
}

impl Disk {
    fn new() -> Self {
        Self {
            inodes: Vec::new(),
            durable_dir: BTreeMap::new(),
            live_dir: BTreeMap::new(),
            dir_log: Vec::new(),
            bytes_written: 0,
        }
    }

    fn total_bytes(&self) -> usize {
        self.live_dir
            .values()
            .filter_map(|&id| self.inodes.get(id))
            .map(|ino| ino.current.len())
            .sum()
    }

    fn ensure_file(&mut self, name: &str) -> usize {
        if let Some(&id) = self.live_dir.get(name) {
            return id;
        }
        let id = self.inodes.len();
        self.inodes.push(Inode::new_empty());
        self.live_dir.insert(name.to_owned(), id);
        self.dir_log.push(DirEvent::Create {
            name: name.to_owned(),
            inode: id,
        });
        id
    }

    fn exec(&mut self, cmd: &str) -> String {
        let mut parts = cmd.split(' ');
        match parts.next() {
            Some("read") => {
                let name = parts.next().unwrap_or("");
                match self.live_dir.get(name).and_then(|&id| self.inodes.get(id)) {
                    Some(ino) => format!("data {}", to_hex(&ino.current)),
                    None => "none".to_owned(),
                }
            }
            Some("write") => {
                let name = parts.next().unwrap_or("");
                let offset = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let hex = parts.next().unwrap_or("-");
                let data = if hex == "-" {
                    Vec::new()
                } else {
                    from_hex(hex).unwrap_or_default()
                };
                self.bytes_written = self.bytes_written.saturating_add(data.len());
                let id = self.ensure_file(name);
                if let Some(ino) = self.inodes.get_mut(id) {
                    ino.write(offset, &data);
                }
                "ok".to_owned()
            }
            Some("trunc") => {
                let name = parts.next().unwrap_or("");
                let length = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let id = self.ensure_file(name);
                if let Some(ino) = self.inodes.get_mut(id) {
                    ino.trunc(length);
                }
                "ok".to_owned()
            }
            Some("sync") => {
                let name = parts.next().unwrap_or("");
                if let Some(&id) = self.live_dir.get(name)
                    && let Some(ino) = self.inodes.get_mut(id)
                {
                    ino.sync();
                }
                "ok".to_owned()
            }
            Some("rename") => {
                let from = parts.next().unwrap_or("");
                let to = parts.next().unwrap_or("");
                if let Some(id) = self.live_dir.remove(from) {
                    self.live_dir.insert(to.to_owned(), id);
                    self.dir_log.push(DirEvent::Rename {
                        from: from.to_owned(),
                        to: to.to_owned(),
                        inode: id,
                    });
                }
                "ok".to_owned()
            }
            Some("unlink") => {
                let name = parts.next().unwrap_or("");
                self.live_dir.remove(name);
                self.dir_log.push(DirEvent::Unlink {
                    name: name.to_owned(),
                });
                "ok".to_owned()
            }
            Some("syncdir") => {
                self.durable_dir = self.live_dir.clone();
                self.dir_log.clear();
                "ok".to_owned()
            }
            _ => "ok".to_owned(),
        }
    }

    fn crash(&mut self, seed: &mut u64, mode: CrashMode) {
        let keep = match mode {
            CrashMode::Mix => next_usize(seed, self.dir_log.len().saturating_add(1)),
        };
        let mut dir = self.durable_dir.clone();
        for ev in self.dir_log.iter().take(keep) {
            match ev {
                DirEvent::Create { name, inode } => {
                    dir.insert(name.clone(), *inode);
                }
                DirEvent::Rename { from, to, inode } => {
                    dir.remove(from);
                    dir.insert(to.clone(), *inode);
                }
                DirEvent::Unlink { name } => {
                    dir.remove(name);
                }
            }
        }
        for ino in &mut self.inodes {
            ino.crash(seed, mode);
        }
        self.durable_dir = dir.clone();
        self.live_dir = dir;
        self.dir_log.clear();
    }
}

fn next_usize(seed: &mut u64, bound: usize) -> usize {
    if bound <= 1 {
        return 0;
    }
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    let r = usize::try_from(*seed >> 33).unwrap_or(0);
    r % bound
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    if bytes.is_empty() {
        return "-".to_owned();
    }
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        let hi = usize::from(byte >> 4);
        let lo = usize::from(byte & 0x0f);
        if let (Some(&h), Some(&l)) = (DIGITS.get(hi), DIGITS.get(lo)) {
            out.push(char::from(h));
            out.push(char::from(l));
        }
    }
    out
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &[hi_b, lo_b] in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(hi_b)?;
        let lo = hex_nibble(lo_b)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Debug)]
enum Req {
    Put(String, String),
    Del(String),
    Batch(Vec<(String, Option<String>)>),
    Get(String),
}

impl Req {
    fn format(&self) -> String {
        match self {
            Self::Put(k, v) => format!("put {k} {v}"),
            Self::Del(k) => format!("del {k}"),
            Self::Batch(pairs) => {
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
            Self::Get(k) => format!("get {k}"),
        }
    }

    fn apply(&self, model: &mut BTreeMap<String, String>) {
        match self {
            Self::Put(k, v) => {
                model.insert(k.clone(), v.clone());
            }
            Self::Del(k) => {
                model.remove(k);
            }
            Self::Batch(pairs) => {
                for (k, v) in pairs {
                    match v {
                        Some(val) => {
                            model.insert(k.clone(), val.clone());
                        }
                        None => {
                            model.remove(k);
                        }
                    }
                }
            }
            Self::Get(_) => {}
        }
    }
}

fn drive_request(
    machine: &mut Machine,
    disk: &mut Disk,
    req: &str,
) -> Result<(String, usize), String> {
    let mut out = machine.answer(req);
    let mut ops = 0usize;
    while !out.starts_with("reply ") {
        ops += 1;
        if ops > 200 {
            return Err(format!("exceeded 200 disk ops on {req}"));
        }
        let resp = disk.exec(&out);
        out = machine.answer(&resp);
    }
    Ok((out, ops))
}

fn check_model_matches(
    machine: &mut Machine,
    disk: &mut Disk,
    model: &BTreeMap<String, String>,
    keys: &[String],
) -> Result<(), String> {
    for key in keys {
        let (reply, _) = drive_request(machine, disk, &format!("get {key}"))?;
        let expected = match model.get(key) {
            Some(v) => format!("reply val {v}"),
            None => "reply none".to_owned(),
        };
        if reply != expected {
            return Err(format!("key {key}: expected {expected}, got {reply}"));
        }
    }
    Ok(())
}

fn token_strategy() -> impl Strategy<Value = String> {
    let keys: Vec<String> = (0..20).map(|i| format!("k{i}")).collect();
    prop::sample::select(keys)
}

fn val_strategy() -> impl Strategy<Value = String> {
    "[a-z0-9]{1,8}"
}

fn req_strategy() -> impl Strategy<Value = Req> {
    prop_oneof![
        (token_strategy(), val_strategy()).prop_map(|(k, v)| Req::Put(k, v)),
        token_strategy().prop_map(Req::Del),
        token_strategy().prop_map(Req::Get),
        (
            1usize..=6,
            proptest::collection::vec(
                (token_strategy(), proptest::option::of(val_strategy())),
                1..=6
            )
        )
            .prop_map(|(_n, raw)| {
                let mut seen = BTreeMap::new();
                for (k, v) in raw {
                    seen.entry(k).or_insert(v);
                }
                Req::Batch(seen.into_iter().collect())
            }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn random_workload_and_crashes(
        reqs in prop::collection::vec(req_strategy(), 1..60),
        crash_at in any::<u64>(),
        seed_init in any::<u64>(),
    ) {
        let keys: Vec<String> = (0..20).map(|i| format!("k{i}")).collect();
        let mut disk = Disk::new();
        let mut machine = Machine::new();
        let mut model = BTreeMap::new();
        let mut seed = seed_init;

        let (open_reply, _) = drive_request(&mut machine, &mut disk, "open")
            .map_err(TestCaseError::fail)?;
        prop_assert_eq!(open_reply, "reply ready");

        for (idx, req) in reqs.iter().enumerate() {
            let do_crash = (crash_at.wrapping_add(u64::try_from(idx).unwrap_or(0))) % 7 == 0;
            if do_crash && !matches!(req, Req::Get(_)) {
                let before = model.clone();
                let mut after = model.clone();
                req.apply(&mut after);

                let mut pending = machine.answer(&req.format());
                let stop_after = next_usize(&mut seed, 10);
                let mut ops = 0usize;
                let mut replied = false;
                while !pending.starts_with("reply ") {
                    let resp = disk.exec(&pending);
                    ops += 1;
                    if ops >= stop_after {
                        break;
                    }
                    pending = machine.answer(&resp);
                }
                if pending.starts_with("reply ") {
                    replied = true;
                }

                disk.crash(&mut seed, CrashMode::Mix);
                let mut reopened = Machine::new();
                let (r, _) = drive_request(&mut reopened, &mut disk, "open")
                    .map_err(TestCaseError::fail)?;
                prop_assert_eq!(r, "reply ready");
                prop_assert!(disk.total_bytes() <= 4096);

                let mut got_model = BTreeMap::new();
                for k in &keys {
                    let (ans, _) = drive_request(&mut reopened, &mut disk, &format!("get {k}"))
                        .map_err(TestCaseError::fail)?;
                    if let Some(v) = ans.strip_prefix("reply val ") {
                        got_model.insert(k.clone(), v.to_owned());
                    }
                }
                if replied {
                    prop_assert_eq!(&got_model, &after);
                    model = after;
                } else {
                    prop_assert!(got_model == before || got_model == after);
                    model = got_model;
                }

                disk.crash(&mut seed, CrashMode::Mix);
                let mut stable = Machine::new();
                let (r2, _) = drive_request(&mut stable, &mut disk, "open")
                    .map_err(TestCaseError::fail)?;
                prop_assert_eq!(r2, "reply ready");
                check_model_matches(&mut stable, &mut disk, &model, &keys)
                    .map_err(TestCaseError::fail)?;
                machine = stable;
            } else {
                let (reply, _) = drive_request(&mut machine, &mut disk, &req.format())
                    .map_err(TestCaseError::fail)?;
                prop_assert!(disk.total_bytes() <= 4096);
                match req {
                    Req::Get(k) => {
                        let expected = match model.get(k) {
                            Some(v) => format!("reply val {v}"),
                            None => "reply none".to_owned(),
                        };
                        prop_assert_eq!(reply, expected);
                    }
                    Req::Put(_, _) | Req::Del(_) | Req::Batch(_) => {
                        prop_assert_eq!(reply, "reply ok");
                        req.apply(&mut model);
                    }
                }
            }
        }
    }
}

#[test]
fn write_amplification_500_changes() {
    let mut disk = Disk::new();
    let mut machine = Machine::new();
    let (r, _) = drive_request(&mut machine, &mut disk, "open").unwrap_or_else(|e| {
        assert_eq!(e, "");
        (String::new(), 0)
    });
    assert_eq!(r, "reply ready");
    let mut model = BTreeMap::new();
    for i in 0..500usize {
        let k = format!("key{:05}", i % 20);
        let v = format!("val{i:05}");
        let req = Req::Put(k, v);
        let (reply, _) = drive_request(&mut machine, &mut disk, &req.format())
            .unwrap_or_else(|_| (String::new(), 0));
        assert_eq!(reply, "reply ok");
        assert!(disk.total_bytes() <= 4096);
        req.apply(&mut model);
    }
    let avg = disk.bytes_written / 500;
    assert!(avg <= 128, "average bytes written per change was {avg}");
}

#[test]
fn write_amplification_500_max_batches() {
    let mut disk = Disk::new();
    let mut machine = Machine::new();
    let (r, _) =
        drive_request(&mut machine, &mut disk, "open").unwrap_or_else(|_| (String::new(), 0));
    assert_eq!(r, "reply ready");
    for i in 0..500usize {
        let pairs: Vec<(String, Option<String>)> = (0..6usize)
            .map(|j| {
                let k = format!("key{:05}", (i + j) % 20);
                let v = format!("val{i:05}");
                (k, Some(v))
            })
            .collect();
        let req = Req::Batch(pairs);
        let (reply, _) = drive_request(&mut machine, &mut disk, &req.format())
            .unwrap_or_else(|_| (String::new(), 0));
        assert_eq!(reply, "reply ok");
        assert!(disk.total_bytes() <= 4096);
    }
    let avg = disk.bytes_written / 500;
    assert!(avg <= 128, "average bytes written per max batch was {avg}");
}

#[test]
fn check_catches_corrupted_model() {
    let mut disk = Disk::new();
    let mut machine = Machine::new();
    let _ = drive_request(&mut machine, &mut disk, "open");
    let _ = drive_request(&mut machine, &mut disk, "put k0 val0");
    let mut wrong_model = BTreeMap::new();
    wrong_model.insert("k0".to_owned(), "wrong".to_owned());
    let keys = vec!["k0".to_owned()];
    assert!(check_model_matches(&mut machine, &mut disk, &wrong_model, &keys).is_err());
}

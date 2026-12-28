use std::collections::BTreeMap;
use std::fmt::Write as _;

const SNAP_MAGIC: [u8; 4] = *b"SNP1";
const WAL_MAGIC: [u8; 4] = *b"WAL1";
const WAL_HEADER_LEN: usize = 8;
const WAL_COMPACT_THRESHOLD: usize = 3200;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Key(Vec<u8>);

impl Key {
    fn parse(s: &str) -> Option<Self> {
        let bytes = s.as_bytes();
        if bytes.is_empty() || bytes.len() > 8 {
            return None;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return None;
        }
        Some(Self(bytes.to_vec()))
    }

    fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Value(Vec<u8>);

impl Value {
    fn parse(s: &str) -> Option<Self> {
        let bytes = s.as_bytes();
        if bytes.is_empty() || bytes.len() > 8 {
            return None;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return None;
        }
        Some(Self(bytes.to_vec()))
    }

    fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Op {
    Put(Key, Value),
    Del(Key),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Request {
    Open,
    Get(Key),
    Mutate(Vec<Op>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum DiskReply {
    Ok,
    None,
    Data(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpenStep {
    CheckSnapTmp,
    UnlinkSnapTmp,
    SyncDirAfterUnlink,
    ReadSnap,
    ReadWal,
    TruncWalTail,
    SyncWalTail,
    ResetWalTrunc,
    ResetWalSyncTrunc,
    ResetWalWrite,
    ResetWalSyncWrite,
    ResetWalSyncDir,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AppendStep {
    WriteWal { ops: Vec<Op>, new_offset: usize },
    SyncWal { ops: Vec<Op>, new_offset: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CompactStep {
    WriteSnapTmp {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    SyncSnapTmp {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    RenameSnap {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    SyncDir {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    TruncWal {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    SyncWalTrunc {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    WriteWalHeader {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
    SyncWalHeader {
        new_map: BTreeMap<Key, Value>,
        new_epoch: u32,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    NeedOpen,
    Opening(OpenStep),
    Idle,
    Appending(AppendStep),
    Compacting(CompactStep),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
    map: BTreeMap<Key, Value>,
    epoch: u32,
    wal_offset: usize,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let phase = std::mem::replace(&mut self.phase, Phase::Idle);
        match phase {
            Phase::NeedOpen => {
                if let Some(Request::Open) = parse_request(line) {
                    self.map.clear();
                    self.epoch = 0;
                    self.wal_offset = 0;
                    self.phase = Phase::Opening(OpenStep::CheckSnapTmp);
                    "read snap.tmp".to_owned()
                } else {
                    self.phase = Phase::NeedOpen;
                    "reply ready".to_owned()
                }
            }
            Phase::Opening(step) => self.handle_open(step, parse_disk_reply(line)),
            Phase::Idle => self.handle_request(parse_request(line)),
            Phase::Appending(step) => self.handle_append(step, parse_disk_reply(line)),
            Phase::Compacting(step) => self.handle_compact(step, parse_disk_reply(line)),
        }
    }

    fn handle_open(&mut self, step: OpenStep, reply: Option<DiskReply>) -> String {
        match step {
            OpenStep::CheckSnapTmp => match reply {
                Some(DiskReply::Data(_)) => {
                    self.phase = Phase::Opening(OpenStep::UnlinkSnapTmp);
                    "unlink snap.tmp".to_owned()
                }
                Some(DiskReply::None | DiskReply::Ok) | None => {
                    self.phase = Phase::Opening(OpenStep::ReadSnap);
                    "read snap".to_owned()
                }
            },
            OpenStep::UnlinkSnapTmp => {
                self.phase = Phase::Opening(OpenStep::SyncDirAfterUnlink);
                "syncdir".to_owned()
            }
            OpenStep::SyncDirAfterUnlink => {
                self.phase = Phase::Opening(OpenStep::ReadSnap);
                "read snap".to_owned()
            }
            OpenStep::ReadSnap => {
                if let Some(DiskReply::Data(bytes)) = reply
                    && let Some((epoch, map)) = decode_snap(&bytes)
                {
                    self.epoch = epoch;
                    self.map = map;
                }
                self.phase = Phase::Opening(OpenStep::ReadWal);
                "read wal".to_owned()
            }
            OpenStep::ReadWal => match reply {
                Some(DiskReply::Data(bytes)) if wal_header_matches(&bytes, self.epoch) => {
                    let valid_end = replay_wal(&bytes, self.epoch, &mut self.map);
                    self.wal_offset = valid_end;
                    if valid_end < bytes.len() {
                        self.phase = Phase::Opening(OpenStep::TruncWalTail);
                        format!("trunc wal {valid_end}")
                    } else {
                        self.phase = Phase::Idle;
                        "reply ready".to_owned()
                    }
                }
                Some(DiskReply::Data(_)) => {
                    self.phase = Phase::Opening(OpenStep::ResetWalTrunc);
                    "trunc wal 0".to_owned()
                }
                Some(DiskReply::None | DiskReply::Ok) | None => {
                    self.phase = Phase::Opening(OpenStep::ResetWalWrite);
                    let header = encode_wal_header(self.epoch);
                    format!("write wal 0 {}", encode_hex(&header))
                }
            },
            OpenStep::TruncWalTail => {
                self.phase = Phase::Opening(OpenStep::SyncWalTail);
                "sync wal".to_owned()
            }
            OpenStep::SyncWalTail => {
                self.phase = Phase::Idle;
                "reply ready".to_owned()
            }
            OpenStep::ResetWalTrunc => {
                self.phase = Phase::Opening(OpenStep::ResetWalSyncTrunc);
                "sync wal".to_owned()
            }
            OpenStep::ResetWalSyncTrunc => {
                self.phase = Phase::Opening(OpenStep::ResetWalWrite);
                let header = encode_wal_header(self.epoch);
                format!("write wal 0 {}", encode_hex(&header))
            }
            OpenStep::ResetWalWrite => {
                self.phase = Phase::Opening(OpenStep::ResetWalSyncWrite);
                "sync wal".to_owned()
            }
            OpenStep::ResetWalSyncWrite => {
                self.phase = Phase::Opening(OpenStep::ResetWalSyncDir);
                "syncdir".to_owned()
            }
            OpenStep::ResetWalSyncDir => {
                self.wal_offset = WAL_HEADER_LEN;
                self.phase = Phase::Idle;
                "reply ready".to_owned()
            }
        }
    }

    fn handle_request(&mut self, request: Option<Request>) -> String {
        match request {
            Some(Request::Open) => {
                self.map.clear();
                self.epoch = 0;
                self.wal_offset = 0;
                self.phase = Phase::Opening(OpenStep::CheckSnapTmp);
                "read snap.tmp".to_owned()
            }
            Some(Request::Get(key)) => {
                self.phase = Phase::Idle;
                match self.map.get(&key) {
                    Some(val) => format!("reply val {}", val.as_str()),
                    None => "reply none".to_owned(),
                }
            }
            Some(Request::Mutate(ops)) => {
                let effective: Vec<Op> = ops
                    .into_iter()
                    .filter(|op| match op {
                        Op::Put(k, v) => self.map.get(k) != Some(v),
                        Op::Del(k) => self.map.contains_key(k),
                    })
                    .collect();
                if effective.is_empty() {
                    self.phase = Phase::Idle;
                    return "reply ok".to_owned();
                }
                let record = encode_wal_record(self.epoch, self.wal_offset, &effective);
                if self.wal_offset + record.len() > WAL_COMPACT_THRESHOLD {
                    let mut new_map = self.map.clone();
                    apply_ops(&mut new_map, &effective);
                    let new_epoch = self.epoch.wrapping_add(1);
                    let snap_bytes = encode_snap(new_epoch, &new_map);
                    self.phase =
                        Phase::Compacting(CompactStep::WriteSnapTmp { new_map, new_epoch });
                    format!("write snap.tmp 0 {}", encode_hex(&snap_bytes))
                } else {
                    let offset = self.wal_offset;
                    let new_offset = offset + record.len();
                    self.phase = Phase::Appending(AppendStep::WriteWal {
                        ops: effective,
                        new_offset,
                    });
                    format!("write wal {offset} {}", encode_hex(&record))
                }
            }
            None => {
                self.phase = Phase::Idle;
                "reply ok".to_owned()
            }
        }
    }

    fn handle_append(&mut self, step: AppendStep, _reply: Option<DiskReply>) -> String {
        match step {
            AppendStep::WriteWal { ops, new_offset } => {
                self.phase = Phase::Appending(AppendStep::SyncWal { ops, new_offset });
                "sync wal".to_owned()
            }
            AppendStep::SyncWal { ops, new_offset } => {
                apply_ops(&mut self.map, &ops);
                self.wal_offset = new_offset;
                self.phase = Phase::Idle;
                "reply ok".to_owned()
            }
        }
    }

    fn handle_compact(&mut self, step: CompactStep, _reply: Option<DiskReply>) -> String {
        match step {
            CompactStep::WriteSnapTmp { new_map, new_epoch } => {
                self.phase = Phase::Compacting(CompactStep::SyncSnapTmp { new_map, new_epoch });
                "sync snap.tmp".to_owned()
            }
            CompactStep::SyncSnapTmp { new_map, new_epoch } => {
                self.phase = Phase::Compacting(CompactStep::RenameSnap { new_map, new_epoch });
                "rename snap.tmp snap".to_owned()
            }
            CompactStep::RenameSnap { new_map, new_epoch } => {
                self.phase = Phase::Compacting(CompactStep::SyncDir { new_map, new_epoch });
                "syncdir".to_owned()
            }
            CompactStep::SyncDir { new_map, new_epoch } => {
                self.phase = Phase::Compacting(CompactStep::TruncWal { new_map, new_epoch });
                "trunc wal 0".to_owned()
            }
            CompactStep::TruncWal { new_map, new_epoch } => {
                self.phase = Phase::Compacting(CompactStep::SyncWalTrunc { new_map, new_epoch });
                "sync wal".to_owned()
            }
            CompactStep::SyncWalTrunc { new_map, new_epoch } => {
                let header = encode_wal_header(new_epoch);
                self.phase = Phase::Compacting(CompactStep::WriteWalHeader { new_map, new_epoch });
                format!("write wal 0 {}", encode_hex(&header))
            }
            CompactStep::WriteWalHeader { new_map, new_epoch } => {
                self.phase = Phase::Compacting(CompactStep::SyncWalHeader { new_map, new_epoch });
                "sync wal".to_owned()
            }
            CompactStep::SyncWalHeader { new_map, new_epoch } => {
                self.map = new_map;
                self.epoch = new_epoch;
                self.wal_offset = WAL_HEADER_LEN;
                self.phase = Phase::Idle;
                "reply ok".to_owned()
            }
        }
    }
}

fn apply_ops(map: &mut BTreeMap<Key, Value>, ops: &[Op]) {
    for op in ops {
        match op {
            Op::Put(k, v) => {
                map.insert(k.clone(), v.clone());
            }
            Op::Del(k) => {
                map.remove(k);
            }
        }
    }
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split(' ');
    match parts.next()? {
        "open" => Some(Request::Open),
        "get" => Some(Request::Get(Key::parse(parts.next()?)?)),
        "put" => {
            let k = Key::parse(parts.next()?)?;
            let v = Value::parse(parts.next()?)?;
            Some(Request::Mutate(vec![Op::Put(k, v)]))
        }
        "del" => {
            let k = Key::parse(parts.next()?)?;
            Some(Request::Mutate(vec![Op::Del(k)]))
        }
        "batch" => {
            let n: usize = parts.next()?.parse().ok()?;
            let mut ops = Vec::with_capacity(n);
            for _ in 0..n {
                let k = Key::parse(parts.next()?)?;
                let v_str = parts.next()?;
                if v_str == "-" {
                    ops.push(Op::Del(k));
                } else {
                    ops.push(Op::Put(k, Value::parse(v_str)?));
                }
            }
            Some(Request::Mutate(ops))
        }
        _ => None,
    }
}

fn parse_disk_reply(line: &str) -> Option<DiskReply> {
    if line == "ok" {
        return Some(DiskReply::Ok);
    }
    if line == "none" {
        return Some(DiskReply::None);
    }
    if let Some(rest) = line.strip_prefix("data ") {
        if rest == "-" {
            return Some(DiskReply::Data(Vec::new()));
        }
        return decode_hex(rest).map(DiskReply::Data);
    }
    None
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(*pair.first()?)?;
        let lo = hex_nibble(*pair.get(1)?)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for part in parts {
        for &byte in *part {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }
    !crc
}

fn encode_wal_header(epoch: u32) -> [u8; WAL_HEADER_LEN] {
    let mut out = [0u8; WAL_HEADER_LEN];
    let ep = epoch.to_be_bytes();
    out.copy_from_slice(&[
        WAL_MAGIC[0],
        WAL_MAGIC[1],
        WAL_MAGIC[2],
        WAL_MAGIC[3],
        ep[0],
        ep[1],
        ep[2],
        ep[3],
    ]);
    out
}

fn wal_header_matches(bytes: &[u8], epoch: u32) -> bool {
    bytes.get(0..WAL_HEADER_LEN) == Some(&encode_wal_header(epoch))
}

fn encode_wal_record(epoch: u32, offset: usize, ops: &[Op]) -> Vec<u8> {
    let mut payload = Vec::new();
    let count = u8::try_from(ops.len()).unwrap_or(0);
    payload.push(count);
    for op in ops {
        match op {
            Op::Put(k, v) => {
                let kl = u8::try_from(k.as_bytes().len()).unwrap_or(0);
                let vl = u8::try_from(v.as_bytes().len()).unwrap_or(0);
                payload.push((kl << 4) | vl);
                payload.extend_from_slice(k.as_bytes());
                payload.extend_from_slice(v.as_bytes());
            }
            Op::Del(k) => {
                let kl = u8::try_from(k.as_bytes().len()).unwrap_or(0);
                payload.push(kl << 4);
                payload.extend_from_slice(k.as_bytes());
            }
        }
    }
    let payload_len = u8::try_from(payload.len()).unwrap_or(0);
    let offset_u32 = u32::try_from(offset).unwrap_or(0);
    let len_buf = [payload_len];
    let checksum = crc32(&[
        &epoch.to_be_bytes(),
        &offset_u32.to_be_bytes(),
        &len_buf,
        &payload,
    ]);
    let mut record = Vec::with_capacity(1 + payload.len() + 4);
    record.push(payload_len);
    record.extend_from_slice(&payload);
    record.extend_from_slice(&checksum.to_be_bytes());
    record
}

fn decode_wal_record(bytes: &[u8], epoch: u32, offset: usize) -> Option<(Vec<Op>, usize)> {
    let payload_len = usize::from(*bytes.get(offset)?);
    if payload_len == 0 {
        return None;
    }
    let payload_start = offset.checked_add(1)?;
    let payload_end = payload_start.checked_add(payload_len)?;
    let crc_end = payload_end.checked_add(4)?;
    let payload = bytes.get(payload_start..payload_end)?;
    let crc_slice = bytes.get(payload_end..crc_end)?;
    let stored_crc = u32::from_be_bytes([
        *crc_slice.first()?,
        *crc_slice.get(1)?,
        *crc_slice.get(2)?,
        *crc_slice.get(3)?,
    ]);
    let offset_u32 = u32::try_from(offset).ok()?;
    let len_buf = [u8::try_from(payload_len).ok()?];
    let expected_crc = crc32(&[
        &epoch.to_be_bytes(),
        &offset_u32.to_be_bytes(),
        &len_buf,
        payload,
    ]);
    if stored_crc != expected_crc {
        return None;
    }
    let ops = decode_ops(payload)?;
    Some((ops, crc_end))
}

fn decode_ops(payload: &[u8]) -> Option<Vec<Op>> {
    let count = usize::from(*payload.first()?);
    if count == 0 || count > 6 {
        return None;
    }
    let mut pos = 1usize;
    let mut ops = Vec::with_capacity(count);
    for _ in 0..count {
        let header = *payload.get(pos)?;
        pos = pos.checked_add(1)?;
        let kl = usize::from(header >> 4);
        let vl = usize::from(header & 0x0F);
        if kl == 0 || kl > 8 || vl > 8 {
            return None;
        }
        let k_end = pos.checked_add(kl)?;
        let k_bytes = payload.get(pos..k_end)?;
        pos = k_end;
        let key = Key(k_bytes.to_vec());
        if vl == 0 {
            ops.push(Op::Del(key));
        } else {
            let v_end = pos.checked_add(vl)?;
            let v_bytes = payload.get(pos..v_end)?;
            pos = v_end;
            ops.push(Op::Put(key, Value(v_bytes.to_vec())));
        }
    }
    if pos != payload.len() {
        return None;
    }
    Some(ops)
}

fn replay_wal(bytes: &[u8], epoch: u32, map: &mut BTreeMap<Key, Value>) -> usize {
    let mut offset = WAL_HEADER_LEN;
    while let Some((ops, next_offset)) = decode_wal_record(bytes, epoch, offset) {
        apply_ops(map, &ops);
        offset = next_offset;
    }
    offset
}

fn encode_snap(epoch: u32, map: &BTreeMap<Key, Value>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&SNAP_MAGIC);
    out.extend_from_slice(&epoch.to_be_bytes());
    let count = u8::try_from(map.len()).unwrap_or(0);
    out.push(count);
    for (k, v) in map {
        let kl = u8::try_from(k.as_bytes().len()).unwrap_or(0);
        let vl = u8::try_from(v.as_bytes().len()).unwrap_or(0);
        out.push((kl << 4) | vl);
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(v.as_bytes());
    }
    let checksum = crc32(&[&out]);
    out.extend_from_slice(&checksum.to_be_bytes());
    out
}

fn decode_snap(bytes: &[u8]) -> Option<(u32, BTreeMap<Key, Value>)> {
    if bytes.len() < 13 {
        return None;
    }
    let body_end = bytes.len().checked_sub(4)?;
    let body = bytes.get(0..body_end)?;
    let crc_slice = bytes.get(body_end..)?;
    let stored_crc = u32::from_be_bytes([
        *crc_slice.first()?,
        *crc_slice.get(1)?,
        *crc_slice.get(2)?,
        *crc_slice.get(3)?,
    ]);
    if crc32(&[body]) != stored_crc {
        return None;
    }
    if body.get(0..4) != Some(&SNAP_MAGIC) {
        return None;
    }
    let ep_slice = body.get(4..8)?;
    let epoch = u32::from_be_bytes([
        *ep_slice.first()?,
        *ep_slice.get(1)?,
        *ep_slice.get(2)?,
        *ep_slice.get(3)?,
    ]);
    let count = usize::from(*body.get(8)?);
    let mut pos = 9usize;
    let mut map = BTreeMap::new();
    for _ in 0..count {
        let header = *body.get(pos)?;
        pos = pos.checked_add(1)?;
        let kl = usize::from(header >> 4);
        let vl = usize::from(header & 0x0F);
        if kl == 0 || kl > 8 || vl == 0 || vl > 8 {
            return None;
        }
        let k_end = pos.checked_add(kl)?;
        let k_bytes = body.get(pos..k_end)?;
        pos = k_end;
        let v_end = pos.checked_add(vl)?;
        let v_bytes = body.get(pos..v_end)?;
        pos = v_end;
        map.insert(Key(k_bytes.to_vec()), Value(v_bytes.to_vec()));
    }
    if pos != body.len() {
        return None;
    }
    Some((epoch, map))
}

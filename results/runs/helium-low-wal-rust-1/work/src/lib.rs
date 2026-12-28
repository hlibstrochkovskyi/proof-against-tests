use std::collections::{BTreeMap, VecDeque};

const SNAP_FILE: &str = "snap";
const SNAP_TMP_FILE: &str = "snap.tmp";
const WAL_FILE: &str = "wal";
const SNAP_MAGIC: [u8; 4] = *b"SNP1";
const WAL_LIMIT: usize = 3200;
const MAX_BATCH: usize = 6;
const MAX_KEY_VAL_LEN: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Op {
    Read(String),
    Write {
        file: String,
        offset: usize,
        data: Vec<u8>,
    },
    Trunc {
        file: String,
        length: usize,
    },
    Sync(String),
    Rename {
        from: String,
        to: String,
    },
    Unlink(String),
    SyncDir,
}

impl Op {
    fn format(&self) -> String {
        match self {
            Self::Read(file) => format!("read {file}"),
            Self::Write { file, offset, data } => format!("write {file} {offset} {}", to_hex(data)),
            Self::Trunc { file, length } => format!("trunc {file} {length}"),
            Self::Sync(file) => format!("sync {file}"),
            Self::Rename { from, to } => format!("rename {from} {to}"),
            Self::Unlink(file) => format!("unlink {file}"),
            Self::SyncDir => "syncdir".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Change {
    key: String,
    value: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OpenStage {
    ReadingSnap,
    ReadingWal,
    ReadingTmp,
    Stabilizing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum State {
    #[default]
    Idle,
    Opening {
        stage: OpenStage,
        snap_data: Option<Vec<u8>>,
        wal_data: Option<Vec<u8>>,
        tmp_exists: bool,
        queue: VecDeque<Op>,
    },
    Mutating {
        changes: Vec<Change>,
        next_seq: u32,
        next_wal_len: usize,
        queue: VecDeque<Op>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    map: BTreeMap<String, String>,
    seq: u32,
    wal_len: usize,
    wal_exists: bool,
    state: State,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match std::mem::take(&mut self.state) {
            State::Idle => self.handle_request(line),
            State::Opening {
                stage,
                snap_data,
                wal_data,
                tmp_exists,
                queue,
            } => self.handle_open(line, stage, snap_data, wal_data, tmp_exists, queue),
            State::Mutating {
                changes,
                next_seq,
                next_wal_len,
                queue,
            } => self.handle_mutate(line, changes, next_seq, next_wal_len, queue),
        }
    }

    fn handle_request(&mut self, line: &str) -> String {
        let mut parts = line.split(' ');
        match parts.next() {
            Some("open") => {
                self.state = State::Opening {
                    stage: OpenStage::ReadingSnap,
                    snap_data: None,
                    wal_data: None,
                    tmp_exists: false,
                    queue: VecDeque::new(),
                };
                Op::Read(SNAP_FILE.to_owned()).format()
            }
            Some("get") => {
                let key = parts.next().unwrap_or("");
                match self.map.get(key) {
                    Some(val) => format!("reply val {val}"),
                    None => "reply none".to_owned(),
                }
            }
            Some("put") => {
                let key = parts.next().unwrap_or("").to_owned();
                let val = parts.next().unwrap_or("").to_owned();
                self.start_mutation(vec![Change {
                    key,
                    value: Some(val),
                }])
            }
            Some("del") => {
                let key = parts.next().unwrap_or("").to_owned();
                self.start_mutation(vec![Change { key, value: None }])
            }
            Some("batch") => {
                let count = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let mut changes = Vec::with_capacity(count);
                for _ in 0..count {
                    let key = parts.next().unwrap_or("").to_owned();
                    let raw_val = parts.next().unwrap_or("-");
                    let value = if raw_val == "-" {
                        None
                    } else {
                        Some(raw_val.to_owned())
                    };
                    changes.push(Change { key, value });
                }
                self.start_mutation(changes)
            }
            _ => "reply ok".to_owned(),
        }
    }

    fn start_mutation(&mut self, changes: Vec<Change>) -> String {
        let next_seq = self.seq.wrapping_add(1);
        let record = encode_wal_record(next_seq, &changes);
        let mut queue = VecDeque::new();
        let write_offset = if self.wal_len.saturating_add(record.len()) > WAL_LIMIT {
            let snap = encode_snap(self.seq, &self.map);
            queue.push_back(Op::Write {
                file: SNAP_TMP_FILE.to_owned(),
                offset: 0,
                data: snap,
            });
            queue.push_back(Op::Sync(SNAP_TMP_FILE.to_owned()));
            queue.push_back(Op::SyncDir);
            queue.push_back(Op::Rename {
                from: SNAP_TMP_FILE.to_owned(),
                to: SNAP_FILE.to_owned(),
            });
            queue.push_back(Op::SyncDir);
            queue.push_back(Op::Trunc {
                file: WAL_FILE.to_owned(),
                length: 0,
            });
            queue.push_back(Op::Sync(WAL_FILE.to_owned()));
            if !self.wal_exists {
                queue.push_back(Op::SyncDir);
                self.wal_exists = true;
            }
            0
        } else {
            self.wal_len
        };

        queue.push_back(Op::Write {
            file: WAL_FILE.to_owned(),
            offset: write_offset,
            data: record.clone(),
        });
        queue.push_back(Op::Sync(WAL_FILE.to_owned()));
        if !self.wal_exists {
            queue.push_back(Op::SyncDir);
            self.wal_exists = true;
        }

        let next_wal_len = write_offset.saturating_add(record.len());
        let first = queue.pop_front();
        self.state = State::Mutating {
            changes,
            next_seq,
            next_wal_len,
            queue,
        };
        match first {
            Some(op) => op.format(),
            None => "reply ok".to_owned(),
        }
    }

    fn handle_open(
        &mut self,
        line: &str,
        stage: OpenStage,
        mut snap_data: Option<Vec<u8>>,
        mut wal_data: Option<Vec<u8>>,
        mut tmp_exists: bool,
        mut queue: VecDeque<Op>,
    ) -> String {
        match stage {
            OpenStage::ReadingSnap => {
                snap_data = parse_read_response(line);
                self.state = State::Opening {
                    stage: OpenStage::ReadingWal,
                    snap_data,
                    wal_data,
                    tmp_exists,
                    queue,
                };
                Op::Read(WAL_FILE.to_owned()).format()
            }
            OpenStage::ReadingWal => {
                wal_data = parse_read_response(line);
                self.state = State::Opening {
                    stage: OpenStage::ReadingTmp,
                    snap_data,
                    wal_data,
                    tmp_exists,
                    queue,
                };
                Op::Read(SNAP_TMP_FILE.to_owned()).format()
            }
            OpenStage::ReadingTmp => {
                tmp_exists = parse_read_response(line).is_some();
                let (snap_seq, mut map) = match snap_data.as_deref() {
                    Some(bytes) => decode_snap(bytes).unwrap_or((0, BTreeMap::new())),
                    None => (0, BTreeMap::new()),
                };
                let (wal_seq, wal_is_nonempty) = match wal_data.as_deref() {
                    Some(bytes) => (replay_wal(bytes, snap_seq, &mut map), !bytes.is_empty()),
                    None => (snap_seq, false),
                };
                self.map = map;
                self.seq = wal_seq;
                self.wal_exists = wal_data.is_some();
                self.wal_len = 0;

                if tmp_exists {
                    queue.push_back(Op::Unlink(SNAP_TMP_FILE.to_owned()));
                    queue.push_back(Op::SyncDir);
                }
                if wal_is_nonempty {
                    let snap = encode_snap(self.seq, &self.map);
                    queue.push_back(Op::Write {
                        file: SNAP_TMP_FILE.to_owned(),
                        offset: 0,
                        data: snap,
                    });
                    queue.push_back(Op::Sync(SNAP_TMP_FILE.to_owned()));
                    queue.push_back(Op::SyncDir);
                    queue.push_back(Op::Rename {
                        from: SNAP_TMP_FILE.to_owned(),
                        to: SNAP_FILE.to_owned(),
                    });
                    queue.push_back(Op::SyncDir);
                    queue.push_back(Op::Trunc {
                        file: WAL_FILE.to_owned(),
                        length: 0,
                    });
                    queue.push_back(Op::Sync(WAL_FILE.to_owned()));
                }

                if let Some(op) = queue.pop_front() {
                    self.state = State::Opening {
                        stage: OpenStage::Stabilizing,
                        snap_data: None,
                        wal_data: None,
                        tmp_exists: false,
                        queue,
                    };
                    op.format()
                } else {
                    self.state = State::Idle;
                    "reply ready".to_owned()
                }
            }
            OpenStage::Stabilizing => {
                if let Some(op) = queue.pop_front() {
                    self.state = State::Opening {
                        stage: OpenStage::Stabilizing,
                        snap_data: None,
                        wal_data: None,
                        tmp_exists: false,
                        queue,
                    };
                    op.format()
                } else {
                    self.state = State::Idle;
                    "reply ready".to_owned()
                }
            }
        }
    }

    fn handle_mutate(
        &mut self,
        _line: &str,
        changes: Vec<Change>,
        next_seq: u32,
        next_wal_len: usize,
        mut queue: VecDeque<Op>,
    ) -> String {
        if let Some(op) = queue.pop_front() {
            self.state = State::Mutating {
                changes,
                next_seq,
                next_wal_len,
                queue,
            };
            op.format()
        } else {
            apply_changes(&mut self.map, &changes);
            self.seq = next_seq;
            self.wal_len = next_wal_len;
            self.state = State::Idle;
            "reply ok".to_owned()
        }
    }
}

fn apply_changes(map: &mut BTreeMap<String, String>, changes: &[Change]) {
    for change in changes {
        match &change.value {
            Some(val) => {
                map.insert(change.key.clone(), val.clone());
            }
            None => {
                map.remove(&change.key);
            }
        }
    }
}

fn encode_snap(seq: u32, map: &BTreeMap<String, String>) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&SNAP_MAGIC);
    buf.extend_from_slice(&seq.to_le_bytes());
    let count = u8::try_from(map.len()).unwrap_or(0);
    buf.push(count);
    for (key, val) in map {
        let kb = key.as_bytes();
        let vb = val.as_bytes();
        let klen = u8::try_from(kb.len()).unwrap_or(0);
        let vlen = u8::try_from(vb.len()).unwrap_or(0);
        buf.push((klen << 4) | vlen);
        buf.extend_from_slice(kb);
        buf.extend_from_slice(vb);
    }
    let crc = crc32(&buf);
    buf.extend_from_slice(&crc.to_le_bytes());
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
    buf
}

fn decode_snap(bytes: &[u8]) -> Option<(u32, BTreeMap<String, String>)> {
    if bytes.len() < 13 {
        return None;
    }
    let magic = bytes.get(0..4)?;
    if magic != SNAP_MAGIC {
        return None;
    }
    let seq_bytes: [u8; 4] = bytes.get(4..8)?.try_into().ok()?;
    let seq = u32::from_le_bytes(seq_bytes);
    let count = usize::from(*bytes.get(8)?);
    let mut pos = 9usize;
    let mut map = BTreeMap::new();
    for _ in 0..count {
        let lens = *bytes.get(pos)?;
        pos += 1;
        let klen = usize::from(lens >> 4);
        let vlen = usize::from(lens & 0x0f);
        if klen == 0 || klen > MAX_KEY_VAL_LEN || vlen == 0 || vlen > MAX_KEY_VAL_LEN {
            return None;
        }
        let key_bytes = bytes.get(pos..pos.checked_add(klen)?)?;
        pos += klen;
        let val_bytes = bytes.get(pos..pos.checked_add(vlen)?)?;
        pos += vlen;
        if !is_valid_token(key_bytes) || !is_valid_token(val_bytes) {
            return None;
        }
        let key = std::str::from_utf8(key_bytes).ok()?.to_owned();
        let val = std::str::from_utf8(val_bytes).ok()?.to_owned();
        map.insert(key, val);
    }
    let crc_bytes: [u8; 4] = bytes.get(pos..pos.checked_add(4)?)?.try_into().ok()?;
    let stored_crc = u32::from_le_bytes(crc_bytes);
    let computed_crc = crc32(bytes.get(0..pos)?);
    if stored_crc != computed_crc {
        return None;
    }
    Some((seq, map))
}

fn encode_wal_record(seq: u32, changes: &[Change]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&seq.to_le_bytes());
    let count = u8::try_from(changes.len()).unwrap_or(0);
    buf.push(count);
    for change in changes {
        let kb = change.key.as_bytes();
        let vb = change.value.as_deref().unwrap_or("").as_bytes();
        let klen = u8::try_from(kb.len()).unwrap_or(0);
        let vlen = u8::try_from(vb.len()).unwrap_or(0);
        buf.push((klen << 4) | vlen);
        buf.extend_from_slice(kb);
        buf.extend_from_slice(vb);
    }
    let crc = crc32(&buf);
    buf.extend_from_slice(&crc.to_le_bytes());
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
    buf
}

fn replay_wal(bytes: &[u8], snap_seq: u32, map: &mut BTreeMap<String, String>) -> u32 {
    let mut offset = 0usize;
    let mut current_seq = snap_seq;
    let mut expected_seq = snap_seq.wrapping_add(1);
    while let Some((rec_seq, changes, next_offset)) = decode_wal_record(bytes, offset) {
        if rec_seq <= snap_seq {
            offset = next_offset;
            continue;
        }
        if rec_seq != expected_seq {
            break;
        }
        apply_changes(map, &changes);
        current_seq = rec_seq;
        expected_seq = expected_seq.wrapping_add(1);
        offset = next_offset;
    }
    current_seq
}

fn decode_wal_record(bytes: &[u8], offset: usize) -> Option<(u32, Vec<Change>, usize)> {
    let seq_end = offset.checked_add(4)?;
    let seq_bytes: [u8; 4] = bytes.get(offset..seq_end)?.try_into().ok()?;
    let seq = u32::from_le_bytes(seq_bytes);
    let count = usize::from(*bytes.get(seq_end)?);
    if count == 0 || count > MAX_BATCH {
        return None;
    }
    let mut pos = seq_end.checked_add(1)?;
    let mut changes = Vec::with_capacity(count);
    for _ in 0..count {
        let lens = *bytes.get(pos)?;
        pos = pos.checked_add(1)?;
        let klen = usize::from(lens >> 4);
        let vlen = usize::from(lens & 0x0f);
        if klen == 0 || klen > MAX_KEY_VAL_LEN || vlen > MAX_KEY_VAL_LEN {
            return None;
        }
        let key_bytes = bytes.get(pos..pos.checked_add(klen)?)?;
        pos = pos.checked_add(klen)?;
        if !is_valid_token(key_bytes) {
            return None;
        }
        let key = std::str::from_utf8(key_bytes).ok()?.to_owned();
        let value = if vlen == 0 {
            None
        } else {
            let val_bytes = bytes.get(pos..pos.checked_add(vlen)?)?;
            pos = pos.checked_add(vlen)?;
            if !is_valid_token(val_bytes) {
                return None;
            }
            Some(std::str::from_utf8(val_bytes).ok()?.to_owned())
        };
        changes.push(Change { key, value });
    }
    let crc_end = pos.checked_add(4)?;
    let crc_bytes: [u8; 4] = bytes.get(pos..crc_end)?.try_into().ok()?;
    let stored_crc = u32::from_le_bytes(crc_bytes);
    let computed_crc = crc32(bytes.get(offset..pos)?);
    if stored_crc != computed_crc {
        return None;
    }
    let aligned_end = crc_end.checked_add(3)? & !3;
    if aligned_end > bytes.len() {
        return None;
    }
    Some((seq, changes, aligned_end))
}

fn is_valid_token(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.len() <= MAX_KEY_VAL_LEN
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn parse_read_response(line: &str) -> Option<Vec<u8>> {
    if line == "none" {
        return None;
    }
    let hex = line.strip_prefix("data ")?;
    if hex == "-" {
        return Some(Vec::new());
    }
    from_hex(hex)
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

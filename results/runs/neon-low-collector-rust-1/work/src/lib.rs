use std::fmt::Write as _;

const MAX_APP_SLOTS: usize = 5;
const MAX_OBJECTS: usize = 16;

const WORD_COLLECT_GEN: u32 = 0;
const WORD_APP_SEQ_BASE: u32 = 10;
const WORD_APP_ROOTS_BASE: u32 = 20;
const WORD_APP_SHADE_BASE: u32 = 30;
const WORD_OBJ_ALLOC_BASE: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ObjId(u8);

impl ObjId {
    fn from_raw(raw: u32) -> Option<Self> {
        let id = u8::try_from(raw).ok()?;
        if (1..=16).contains(&id) {
            Some(Self(id))
        } else {
            None
        }
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }

    fn bit(self) -> u16 {
        let shift = u32::from(self.0.saturating_sub(1));
        1u16.checked_shl(shift).unwrap_or(0)
    }

    fn alloc_word(self) -> u32 {
        WORD_OBJ_ALLOC_BASE + u32::from(self.0.saturating_sub(1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Zero,
    One,
}

impl Field {
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "0" => Some(Self::Zero),
            "1" => Some(Self::One),
            _ => None,
        }
    }

    fn as_u32(self) -> u32 {
        match self {
            Self::Zero => 0,
            Self::One => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct AppSlot(u8);

impl AppSlot {
    fn from_raw(raw: u32) -> Option<Self> {
        let id = u8::try_from(raw).ok()?;
        if usize::from(id) < MAX_APP_SLOTS {
            Some(Self(id))
        } else {
            None
        }
    }

    fn seq_word(self) -> u32 {
        WORD_APP_SEQ_BASE + u32::from(self.0)
    }

    fn roots_word(self) -> u32 {
        WORD_APP_ROOTS_BASE + u32::from(self.0)
    }

    fn shade_word(self) -> u32 {
        WORD_APP_SHADE_BASE + u32::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ObjMask(u16);

impl ObjMask {
    const EMPTY: Self = Self(0);
    const ROOT_ONE: Self = Self(1);

    fn contains(self, obj: ObjId) -> bool {
        (self.0 & obj.bit()) != 0
    }

    fn insert(&mut self, obj: ObjId) {
        self.0 |= obj.bit();
    }

    fn remove(&mut self, obj: ObjId) {
        if obj.0 != 1 {
            self.0 &= !obj.bit();
        }
    }

    fn union_with(&mut self, other: Self) {
        self.0 |= other.0;
    }

    fn first_in_diff(self, other: Self) -> Option<ObjId> {
        let diff = self.0 & !other.0;
        if diff == 0 {
            return None;
        }
        let tz = diff.trailing_zeros();
        ObjId::from_raw(tz + 1)
    }

    fn as_u32(self) -> u32 {
        u32::from(self.0)
    }

    fn from_low_u16(val: u32) -> Self {
        let low = u16::try_from(val & 0xFFFF).unwrap_or(0);
        Self(low)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OutMsg {
    Done,
    DoneVal(u32),
    Load(u32),
    Store(u32, u32),
    Get(ObjId, Field),
    Put(ObjId, Field, u32),
    Take,
    Free(ObjId),
    Pause,
}

impl OutMsg {
    fn format(self) -> String {
        let mut out = String::new();
        let _ = match self {
            Self::Done => write!(out, "done"),
            Self::DoneVal(v) => write!(out, "done {v}"),
            Self::Load(w) => write!(out, "load {w}"),
            Self::Store(w, v) => write!(out, "store {w} {v}"),
            Self::Get(o, f) => write!(out, "get {} {}", o.as_u32(), f.as_u32()),
            Self::Put(o, f, v) => write!(out, "put {} {} {v}", o.as_u32(), f.as_u32()),
            Self::Take => write!(out, "take"),
            Self::Free(o) => write!(out, "free {}", o.as_u32()),
            Self::Pause => write!(out, "pause"),
        };
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum InitRequest {
    App { slot: AppSlot },
    Collector { objects: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AppRequest {
    Read { obj: ObjId, field: Field },
    Write { obj: ObjId, field: Field, val: u32 },
    New,
    Drop { obj: ObjId },
    Rest,
}

fn parse_u32(s: &str) -> Option<u32> {
    s.parse::<u32>().ok()
}

fn parse_init(line: &str) -> Option<InitRequest> {
    let mut parts = line.split(' ');
    match parts.next()? {
        "app" => {
            let slot = AppSlot::from_raw(parse_u32(parts.next()?)?)?;
            let _apps = parse_u32(parts.next()?)?;
            let _objects = parse_u32(parts.next()?)?;
            Some(InitRequest::App { slot })
        }
        "collector" => {
            let _apps = parse_u32(parts.next()?)?;
            let objects = u8::try_from(parse_u32(parts.next()?)?).ok()?;
            if usize::from(objects) <= MAX_OBJECTS {
                Some(InitRequest::Collector { objects })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_app_request(line: &str) -> Option<AppRequest> {
    let mut parts = line.split(' ');
    match parts.next()? {
        "read" => {
            let obj = ObjId::from_raw(parse_u32(parts.next()?)?)?;
            let field = Field::from_str(parts.next()?)?;
            Some(AppRequest::Read { obj, field })
        }
        "write" => {
            let obj = ObjId::from_raw(parse_u32(parts.next()?)?)?;
            let field = Field::from_str(parts.next()?)?;
            let val = parse_u32(parts.next()?)?;
            Some(AppRequest::Write { obj, field, val })
        }
        "new" => Some(AppRequest::New),
        "drop" => {
            let obj = ObjId::from_raw(parse_u32(parts.next()?)?)?;
            Some(AppRequest::Drop { obj })
        }
        "rest" => Some(AppRequest::Rest),
        _ => None,
    }
}

fn pack_shade(gen_num: u32, mask: ObjMask) -> u32 {
    ((gen_num & 0xFFFF) << 16) | mask.as_u32()
}

fn unpack_shade_for_gen(word: u32, gen_num: u32) -> ObjMask {
    if (word >> 16) == (gen_num & 0xFFFF) {
        ObjMask::from_low_u16(word)
    } else {
        ObjMask::EMPTY
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AppPhase {
    Idle,
    InitStoreRoots,
    ReadSeqOdd { obj: ObjId, field: Field },
    ReadLoadGen { obj: ObjId, field: Field },
    ReadGet { gen_num: u32 },
    ReadStoreRoots { val: u32, shade_word: u32 },
    ReadStoreShade { val: u32 },
    ReadSeqEven { val: u32 },
    WriteSeqOdd { obj: ObjId, field: Field, val: u32 },
    WriteLoadGen { obj: ObjId, field: Field, val: u32 },
    WriteStoreShade { obj: ObjId, field: Field, val: u32 },
    WritePut,
    WriteSeqEven,
    NewSeqOdd,
    NewLoadGen,
    NewTake { gen_num: u32 },
    NewStoreRoots { obj: ObjId, shade_word: u32 },
    NewStoreShade { obj: ObjId },
    NewStoreAlloc { obj: ObjId },
    NewSeqEven { obj: ObjId },
    DropStoreRoots,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AppState {
    slot: AppSlot,
    seq: u32,
    held: ObjMask,
    last_gen: u32,
    shaded: ObjMask,
    phase: AppPhase,
}

impl AppState {
    fn new(slot: AppSlot) -> Self {
        Self {
            slot,
            seq: 0,
            held: ObjMask::ROOT_ONE,
            last_gen: 0,
            shaded: ObjMask::EMPTY,
            phase: AppPhase::InitStoreRoots,
        }
    }

    fn shade_for_gen(&mut self, gen_num: u32, obj: ObjId) -> u32 {
        if gen_num != self.last_gen {
            self.last_gen = gen_num;
            self.shaded = ObjMask::EMPTY;
        }
        self.shaded.insert(obj);
        pack_shade(gen_num, self.shaded)
    }

    fn step(&mut self, line: &str) -> OutMsg {
        match self.phase {
            AppPhase::Idle => match parse_app_request(line) {
                Some(AppRequest::Read { obj, field }) => {
                    self.seq = self.seq.wrapping_add(1);
                    self.phase = AppPhase::ReadSeqOdd { obj, field };
                    OutMsg::Store(self.slot.seq_word(), self.seq)
                }
                Some(AppRequest::Write { obj, field, val }) => {
                    self.seq = self.seq.wrapping_add(1);
                    self.phase = AppPhase::WriteSeqOdd { obj, field, val };
                    OutMsg::Store(self.slot.seq_word(), self.seq)
                }
                Some(AppRequest::New) => {
                    self.seq = self.seq.wrapping_add(1);
                    self.phase = AppPhase::NewSeqOdd;
                    OutMsg::Store(self.slot.seq_word(), self.seq)
                }
                Some(AppRequest::Drop { obj }) => {
                    self.held.remove(obj);
                    self.phase = AppPhase::DropStoreRoots;
                    OutMsg::Store(self.slot.roots_word(), self.held.as_u32())
                }
                Some(AppRequest::Rest) | None => OutMsg::Done,
            },
            AppPhase::InitStoreRoots | AppPhase::DropStoreRoots | AppPhase::WriteSeqEven => {
                self.phase = AppPhase::Idle;
                OutMsg::Done
            }
            AppPhase::ReadSeqOdd { obj, field } => {
                self.phase = AppPhase::ReadLoadGen { obj, field };
                OutMsg::Load(WORD_COLLECT_GEN)
            }
            AppPhase::ReadLoadGen { obj, field } => {
                let gen_num = parse_u32(line).unwrap_or(0);
                self.phase = AppPhase::ReadGet { gen_num };
                OutMsg::Get(obj, field)
            }
            AppPhase::ReadGet { gen_num } => {
                let val = parse_u32(line).unwrap_or(0);
                if let Some(obj) = ObjId::from_raw(val) {
                    self.held.insert(obj);
                    let shade_word = self.shade_for_gen(gen_num, obj);
                    self.phase = AppPhase::ReadStoreRoots { val, shade_word };
                    OutMsg::Store(self.slot.roots_word(), self.held.as_u32())
                } else {
                    self.seq = self.seq.wrapping_add(1);
                    self.phase = AppPhase::ReadSeqEven { val };
                    OutMsg::Store(self.slot.seq_word(), self.seq)
                }
            }
            AppPhase::ReadStoreRoots { val, shade_word } => {
                self.phase = AppPhase::ReadStoreShade { val };
                OutMsg::Store(self.slot.shade_word(), shade_word)
            }
            AppPhase::ReadStoreShade { val } => {
                self.seq = self.seq.wrapping_add(1);
                self.phase = AppPhase::ReadSeqEven { val };
                OutMsg::Store(self.slot.seq_word(), self.seq)
            }
            AppPhase::ReadSeqEven { val } => {
                self.phase = AppPhase::Idle;
                OutMsg::DoneVal(val)
            }
            AppPhase::WriteSeqOdd { obj, field, val } => {
                self.phase = AppPhase::WriteLoadGen { obj, field, val };
                OutMsg::Load(WORD_COLLECT_GEN)
            }
            AppPhase::WriteLoadGen { obj, field, val } => {
                let gen_num = parse_u32(line).unwrap_or(0);
                if let Some(val_obj) = ObjId::from_raw(val) {
                    let shade_word = self.shade_for_gen(gen_num, val_obj);
                    self.phase = AppPhase::WriteStoreShade { obj, field, val };
                    OutMsg::Store(self.slot.shade_word(), shade_word)
                } else {
                    self.phase = AppPhase::WritePut;
                    OutMsg::Put(obj, field, val)
                }
            }
            AppPhase::WriteStoreShade { obj, field, val } => {
                self.phase = AppPhase::WritePut;
                OutMsg::Put(obj, field, val)
            }
            AppPhase::WritePut => {
                self.seq = self.seq.wrapping_add(1);
                self.phase = AppPhase::WriteSeqEven;
                OutMsg::Store(self.slot.seq_word(), self.seq)
            }
            AppPhase::NewSeqOdd => {
                self.phase = AppPhase::NewLoadGen;
                OutMsg::Load(WORD_COLLECT_GEN)
            }
            AppPhase::NewLoadGen => {
                let gen_num = parse_u32(line).unwrap_or(0);
                self.phase = AppPhase::NewTake { gen_num };
                OutMsg::Take
            }
            AppPhase::NewTake { gen_num } => {
                let raw = parse_u32(line).unwrap_or(0);
                if let Some(obj) = ObjId::from_raw(raw) {
                    self.held.insert(obj);
                    let shade_word = self.shade_for_gen(gen_num, obj);
                    self.phase = AppPhase::NewStoreRoots { obj, shade_word };
                    OutMsg::Store(self.slot.roots_word(), self.held.as_u32())
                } else {
                    self.seq = self.seq.wrapping_add(1);
                    self.phase = AppPhase::ReadSeqEven { val: raw };
                    OutMsg::Store(self.slot.seq_word(), self.seq)
                }
            }
            AppPhase::NewStoreRoots { obj, shade_word } => {
                self.phase = AppPhase::NewStoreShade { obj };
                OutMsg::Store(self.slot.shade_word(), shade_word)
            }
            AppPhase::NewStoreShade { obj } => {
                self.phase = AppPhase::NewStoreAlloc { obj };
                OutMsg::Store(obj.alloc_word(), 1)
            }
            AppPhase::NewStoreAlloc { obj } => {
                self.seq = self.seq.wrapping_add(1);
                self.phase = AppPhase::NewSeqEven { obj };
                OutMsg::Store(self.slot.seq_word(), self.seq)
            }
            AppPhase::NewSeqEven { obj } => {
                self.phase = AppPhase::Idle;
                OutMsg::DoneVal(obj.as_u32())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum HandshakeKind {
    Initial,
    Final,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CollectorPhase {
    Idle,
    StoreGen,
    HandshakeRead {
        kind: HandshakeKind,
        slot: u8,
    },
    HandshakePause {
        kind: HandshakeKind,
        slot: u8,
        odd_seq: u32,
    },
    HandshakePoll {
        kind: HandshakeKind,
        slot: u8,
        odd_seq: u32,
    },
    SnapAlloc {
        obj: u8,
    },
    ReadRoots {
        slot: u8,
    },
    ReadShadeInit {
        slot: u8,
    },
    ScanField0 {
        obj: ObjId,
    },
    ScanField1 {
        obj: ObjId,
    },
    CheckShade {
        slot: u8,
        prev_marked: ObjMask,
        final_check: bool,
    },
    SweepClearAlloc {
        obj: u8,
    },
    SweepFree {
        obj: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CollectorState {
    objects: u8,
    gen_num: u32,
    snap_alloc: ObjMask,
    marked: ObjMask,
    scanned: ObjMask,
    phase: CollectorPhase,
}

impl CollectorState {
    fn new(objects: u8) -> Self {
        Self {
            objects,
            gen_num: 0,
            snap_alloc: ObjMask::EMPTY,
            marked: ObjMask::EMPTY,
            scanned: ObjMask::EMPTY,
            phase: CollectorPhase::Idle,
        }
    }

    fn start_handshake(&mut self, kind: HandshakeKind) -> OutMsg {
        self.phase = CollectorPhase::HandshakeRead { kind, slot: 0 };
        OutMsg::Load(WORD_APP_SEQ_BASE)
    }

    fn advance_handshake(&mut self, kind: HandshakeKind, slot: u8) -> OutMsg {
        let next = slot + 1;
        if usize::from(next) < MAX_APP_SLOTS {
            self.phase = CollectorPhase::HandshakeRead { kind, slot: next };
            OutMsg::Load(WORD_APP_SEQ_BASE + u32::from(next))
        } else {
            match kind {
                HandshakeKind::Initial => {
                    self.snap_alloc = ObjMask::EMPTY;
                    self.start_snap_alloc(2)
                }
                HandshakeKind::Final => {
                    let prev_marked = self.marked;
                    self.phase = CollectorPhase::CheckShade {
                        slot: 0,
                        prev_marked,
                        final_check: true,
                    };
                    OutMsg::Load(WORD_APP_SHADE_BASE)
                }
            }
        }
    }

    fn start_snap_alloc(&mut self, obj: u8) -> OutMsg {
        if obj <= self.objects {
            self.phase = CollectorPhase::SnapAlloc { obj };
            OutMsg::Load(WORD_OBJ_ALLOC_BASE + u32::from(obj - 1))
        } else {
            self.marked = ObjMask::ROOT_ONE;
            self.scanned = ObjMask::EMPTY;
            self.phase = CollectorPhase::ReadRoots { slot: 0 };
            OutMsg::Load(WORD_APP_ROOTS_BASE)
        }
    }

    fn next_scan_or_check(&mut self) -> OutMsg {
        if let Some(obj) = self.marked.first_in_diff(self.scanned) {
            self.scanned.insert(obj);
            self.phase = CollectorPhase::ScanField0 { obj };
            OutMsg::Get(obj, Field::Zero)
        } else {
            let prev_marked = self.marked;
            self.phase = CollectorPhase::CheckShade {
                slot: 0,
                prev_marked,
                final_check: false,
            };
            OutMsg::Load(WORD_APP_SHADE_BASE)
        }
    }

    fn next_sweep(&mut self, mut obj: u8) -> OutMsg {
        while obj <= self.objects {
            if let Some(oid) = ObjId::from_raw(u32::from(obj))
                && self.snap_alloc.contains(oid)
                && !self.marked.contains(oid)
            {
                self.phase = CollectorPhase::SweepClearAlloc { obj };
                return OutMsg::Store(oid.alloc_word(), 0);
            }
            obj += 1;
        }
        self.phase = CollectorPhase::Idle;
        OutMsg::Done
    }

    fn step(&mut self, line: &str) -> OutMsg {
        match self.phase {
            CollectorPhase::Idle => {
                if line == "collect" {
                    self.gen_num = self.gen_num.wrapping_add(1);
                    self.phase = CollectorPhase::StoreGen;
                    OutMsg::Store(WORD_COLLECT_GEN, self.gen_num)
                } else {
                    OutMsg::Done
                }
            }
            CollectorPhase::StoreGen => self.start_handshake(HandshakeKind::Initial),
            CollectorPhase::HandshakeRead { kind, slot } => {
                let seq = parse_u32(line).unwrap_or(0);
                if (seq & 1) == 1 {
                    self.phase = CollectorPhase::HandshakePause {
                        kind,
                        slot,
                        odd_seq: seq,
                    };
                    OutMsg::Pause
                } else {
                    self.advance_handshake(kind, slot)
                }
            }
            CollectorPhase::HandshakePause {
                kind,
                slot,
                odd_seq,
            } => {
                self.phase = CollectorPhase::HandshakePoll {
                    kind,
                    slot,
                    odd_seq,
                };
                OutMsg::Load(WORD_APP_SEQ_BASE + u32::from(slot))
            }
            CollectorPhase::HandshakePoll {
                kind,
                slot,
                odd_seq,
            } => {
                let seq = parse_u32(line).unwrap_or(0);
                if seq == odd_seq {
                    self.phase = CollectorPhase::HandshakePause {
                        kind,
                        slot,
                        odd_seq,
                    };
                    OutMsg::Pause
                } else {
                    self.advance_handshake(kind, slot)
                }
            }
            CollectorPhase::SnapAlloc { obj } => {
                let val = parse_u32(line).unwrap_or(0);
                if val != 0
                    && let Some(oid) = ObjId::from_raw(u32::from(obj))
                {
                    self.snap_alloc.insert(oid);
                }
                self.start_snap_alloc(obj + 1)
            }
            CollectorPhase::ReadRoots { slot } => {
                let val = parse_u32(line).unwrap_or(0);
                self.marked.union_with(ObjMask::from_low_u16(val));
                self.phase = CollectorPhase::ReadShadeInit { slot };
                OutMsg::Load(WORD_APP_SHADE_BASE + u32::from(slot))
            }
            CollectorPhase::ReadShadeInit { slot } => {
                let val = parse_u32(line).unwrap_or(0);
                self.marked
                    .union_with(unpack_shade_for_gen(val, self.gen_num));
                let next = slot + 1;
                if usize::from(next) < MAX_APP_SLOTS {
                    self.phase = CollectorPhase::ReadRoots { slot: next };
                    OutMsg::Load(WORD_APP_ROOTS_BASE + u32::from(next))
                } else {
                    self.next_scan_or_check()
                }
            }
            CollectorPhase::ScanField0 { obj } => {
                let val = parse_u32(line).unwrap_or(0);
                if let Some(child) = ObjId::from_raw(val) {
                    self.marked.insert(child);
                }
                self.phase = CollectorPhase::ScanField1 { obj };
                OutMsg::Get(obj, Field::One)
            }
            CollectorPhase::ScanField1 { obj: _ } => {
                let val = parse_u32(line).unwrap_or(0);
                if let Some(child) = ObjId::from_raw(val) {
                    self.marked.insert(child);
                }
                self.next_scan_or_check()
            }
            CollectorPhase::CheckShade {
                slot,
                prev_marked,
                final_check,
            } => {
                let val = parse_u32(line).unwrap_or(0);
                self.marked
                    .union_with(unpack_shade_for_gen(val, self.gen_num));
                let next = slot + 1;
                if usize::from(next) < MAX_APP_SLOTS {
                    self.phase = CollectorPhase::CheckShade {
                        slot: next,
                        prev_marked,
                        final_check,
                    };
                    OutMsg::Load(WORD_APP_SHADE_BASE + u32::from(next))
                } else if self.marked != prev_marked {
                    self.next_scan_or_check()
                } else if final_check {
                    self.next_sweep(2)
                } else {
                    self.start_handshake(HandshakeKind::Final)
                }
            }
            CollectorPhase::SweepClearAlloc { obj } => {
                if let Some(oid) = ObjId::from_raw(u32::from(obj)) {
                    self.phase = CollectorPhase::SweepFree { obj };
                    OutMsg::Free(oid)
                } else {
                    self.next_sweep(obj + 1)
                }
            }
            CollectorPhase::SweepFree { obj } => self.next_sweep(obj + 1),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Uninit,
    App(AppState),
    Collector(CollectorState),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    role: Role,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let msg = match &mut self.role {
            Role::Uninit => match parse_init(line) {
                Some(InitRequest::App { slot }) => {
                    let state = AppState::new(slot);
                    let roots_word = slot.roots_word();
                    let held = state.held.as_u32();
                    self.role = Role::App(state);
                    OutMsg::Store(roots_word, held)
                }
                Some(InitRequest::Collector { objects }) => {
                    self.role = Role::Collector(CollectorState::new(objects));
                    OutMsg::Done
                }
                None => OutMsg::Done,
            },
            Role::App(state) => state.step(line),
            Role::Collector(state) => state.step(line),
        };
        msg.format()
    }
}

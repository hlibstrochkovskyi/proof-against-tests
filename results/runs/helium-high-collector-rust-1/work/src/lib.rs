use std::fmt;

const MAX_APPS: usize = 4;
const MAX_APPS_U8: u8 = 4;
const MAX_OBJECTS: u8 = 16;

const W_SLOT_ALLOC: WordIdx = WordIdx(0);
const W_GC_STATE: WordIdx = WordIdx(1);
const APP_WORDS_BASE: u8 = 16;
const APP_WORDS_STRIDE: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct WordIdx(u8);

impl WordIdx {
    fn app_base(slot: Slot) -> u8 {
        APP_WORDS_BASE + slot.0 * APP_WORDS_STRIDE
    }

    fn seq(slot: Slot) -> Self {
        Self(Self::app_base(slot))
    }

    fn held(slot: Slot) -> Self {
        Self(Self::app_base(slot) + 1)
    }

    fn shade_mask(slot: Slot) -> Self {
        Self(Self::app_base(slot) + 2)
    }

    fn shade_epoch(slot: Slot) -> Self {
        Self(Self::app_base(slot) + 3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Slot(u8);

impl Slot {
    fn from_index(idx: u8) -> Self {
        Self(idx)
    }

    fn from_raw(raw: u32) -> Option<Self> {
        let idx = u8::try_from(raw).ok()?;
        if idx < MAX_APPS_U8 {
            Some(Self(idx))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ObjId(u8);

impl ObjId {
    const ROOT: Self = Self(1);

    fn from_raw(raw: u32) -> Option<Self> {
        let id = u8::try_from(raw).ok()?;
        if (1..=MAX_OBJECTS).contains(&id) {
            Some(Self(id))
        } else {
            None
        }
    }

    fn from_bit_index(bit: u32) -> Option<Self> {
        let id = u8::try_from(bit.checked_add(1)?).ok()?;
        if (1..=MAX_OBJECTS).contains(&id) {
            Some(Self(id))
        } else {
            None
        }
    }

    fn raw(self) -> u32 {
        u32::from(self.0)
    }

    fn bit_index(self) -> u32 {
        u32::from(self.0 - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ObjMask(u16);

impl ObjMask {
    const EMPTY: Self = Self(0);
    const ROOT: Self = Self(1);

    fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    fn singleton(obj: ObjId) -> Self {
        Self(1u16 << obj.bit_index())
    }

    fn all_non_root(objects: u8) -> Self {
        let all = 1u32
            .checked_shl(u32::from(objects))
            .unwrap_or(0)
            .wrapping_sub(1);
        let non_root = all & !1u32;
        Self(u16::try_from(non_root).unwrap_or(0))
    }

    fn all(objects: u8) -> Self {
        let all = 1u32
            .checked_shl(u32::from(objects))
            .unwrap_or(0)
            .wrapping_sub(1);
        Self(u16::try_from(all).unwrap_or(0))
    }

    fn raw(self) -> u16 {
        self.0
    }

    fn contains(self, obj: ObjId) -> bool {
        (self.0 & Self::singleton(obj).0) != 0
    }

    fn insert(self, obj: ObjId) -> Self {
        Self(self.0 | Self::singleton(obj).0)
    }

    fn remove(self, obj: ObjId) -> Self {
        Self(self.0 & !Self::singleton(obj).0)
    }

    fn toggle(self, obj: ObjId) -> Self {
        Self(self.0 ^ Self::singleton(obj).0)
    }

    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    fn is_subset_of(self, other: Self) -> bool {
        (self.0 & !other.0) == 0
    }

    fn pop_lowest(self) -> Option<(ObjId, Self)> {
        if self.0 == 0 {
            return None;
        }
        let bit = self.0.trailing_zeros();
        let rest = Self(self.0 & !(1u16 << bit));
        ObjId::from_bit_index(bit).map(|obj| (obj, rest))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Zero,
    One,
}

impl Field {
    fn from_token(tok: &str) -> Option<Self> {
        match tok {
            "0" => Some(Self::Zero),
            "1" => Some(Self::One),
            _ => None,
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::Zero => 0,
            Self::One => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Epoch(u32);

impl Epoch {
    const NONE: Self = Self(0);

    fn next(self) -> Self {
        let candidate = self.0.wrapping_add(1);
        if candidate == 0 {
            Self(1)
        } else {
            Self(candidate)
        }
    }

    fn raw(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum GcState {
    Idle(Epoch),
    Marking(Epoch),
}

impl GcState {
    fn encode(self) -> u32 {
        match self {
            Self::Idle(ep) => ep.raw() << 1,
            Self::Marking(ep) => (ep.raw() << 1) | 1,
        }
    }

    fn decode(raw: u32) -> Self {
        let ep = Epoch(raw >> 1);
        if (raw & 1) == 1 {
            Self::Marking(ep)
        } else {
            Self::Idle(ep)
        }
    }
}

fn pack_held(taken: ObjMask, held: ObjMask) -> u32 {
    (u32::from(taken.raw()) << 16) | u32::from(held.raw())
}

fn unpack_held(raw: u32) -> (ObjMask, ObjMask) {
    let taken = u16::try_from(raw >> 16).unwrap_or(0);
    let held = u16::try_from(raw & 0xFFFF).unwrap_or(0);
    (ObjMask::from_raw(taken), ObjMask::from_raw(held))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    AppInit {
        apps: u8,
        objects: u8,
    },
    CollectorInit {
        apps: u8,
        objects: u8,
    },
    Read {
        obj: ObjId,
        field: Field,
    },
    Write {
        obj: ObjId,
        field: Field,
        val: Option<ObjId>,
    },
    New,
    Drop {
        obj: ObjId,
    },
    Rest,
    Collect,
}

fn parse_u8(tok: &str) -> Option<u8> {
    tok.parse::<u8>().ok()
}

fn parse_u32(tok: &str) -> Option<u32> {
    tok.parse::<u32>().ok()
}

fn parse_obj(tok: &str) -> Option<ObjId> {
    ObjId::from_raw(parse_u32(tok)?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FieldVal {
    Empty,
    Obj(ObjId),
}

impl FieldVal {
    fn into_opt(self) -> Option<ObjId> {
        match self {
            Self::Empty => None,
            Self::Obj(id) => Some(id),
        }
    }
}

fn parse_field_val(tok: &str) -> Option<FieldVal> {
    let v = parse_u32(tok)?;
    if v == 0 {
        Some(FieldVal::Empty)
    } else {
        ObjId::from_raw(v).map(FieldVal::Obj)
    }
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split(' ');
    let cmd = parts.next()?;
    let req = match cmd {
        "app" => {
            let _id = parts.next()?;
            let apps = parse_u8(parts.next()?)?;
            let objects = parse_u8(parts.next()?)?;
            Request::AppInit { apps, objects }
        }
        "collector" => {
            let apps = parse_u8(parts.next()?)?;
            let objects = parse_u8(parts.next()?)?;
            Request::CollectorInit { apps, objects }
        }
        "read" => {
            let obj = parse_obj(parts.next()?)?;
            let field = Field::from_token(parts.next()?)?;
            Request::Read { obj, field }
        }
        "write" => {
            let obj = parse_obj(parts.next()?)?;
            let field = Field::from_token(parts.next()?)?;
            let val = parse_field_val(parts.next()?)?.into_opt();
            Request::Write { obj, field, val }
        }
        "new" => Request::New,
        "drop" => {
            let obj = parse_obj(parts.next()?)?;
            Request::Drop { obj }
        }
        "rest" => Request::Rest,
        "collect" => Request::Collect,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(req)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Load(WordIdx),
    Store(WordIdx, u32),
    Add(WordIdx, u32),
    Get(ObjId, Field),
    Put(ObjId, Field, Option<ObjId>),
    Take,
    Free(ObjId),
    Pause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Answer {
    Done,
    DoneValue(Option<ObjId>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Op(Op),
    Answer(Answer),
}

impl fmt::Display for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Op(Op::Load(w)) => write!(f, "load {}", w.0),
            Self::Op(Op::Store(w, v)) => write!(f, "store {} {v}", w.0),
            Self::Op(Op::Add(w, d)) => write!(f, "add {} {d}", w.0),
            Self::Op(Op::Get(o, field)) => write!(f, "get {} {}", o.raw(), field.as_u8()),
            Self::Op(Op::Put(o, field, v)) => {
                let raw = v.map_or(0, ObjId::raw);
                write!(f, "put {} {} {raw}", o.raw(), field.as_u8())
            }
            Self::Op(Op::Take) => write!(f, "take"),
            Self::Op(Op::Free(o)) => write!(f, "free {}", o.raw()),
            Self::Op(Op::Pause) => write!(f, "pause"),
            Self::Answer(Answer::Done) => write!(f, "done"),
            Self::Answer(Answer::DoneValue(v)) => {
                let raw = v.map_or(0, ObjId::raw);
                write!(f, "done {raw}")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AfterShade {
    ReadExit {
        val: ObjId,
    },
    WritePut {
        obj: ObjId,
        field: Field,
        val: ObjId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AppPending {
    ClaimSlot,
    ReadEnter {
        obj: ObjId,
        field: Field,
    },
    ReadGet,
    ReadHeldStored {
        val: ObjId,
    },
    WriteEnter {
        obj: ObjId,
        field: Field,
        val: Option<ObjId>,
    },
    ShadeLoadState {
        after: AfterShade,
        val: ObjId,
    },
    ShadeStoreMask {
        after: AfterShade,
        store_epoch: Option<Epoch>,
    },
    ShadeStoreEpoch {
        after: AfterShade,
    },
    WritePut,
    NewEnter,
    NewTake,
    NewHeldStored {
        obj: ObjId,
    },
    Exit {
        answer: Answer,
    },
    DropStore,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AppState {
    slot: Slot,
    seq: u32,
    held: ObjMask,
    taken: ObjMask,
    shade_epoch: Epoch,
    shade_mask: ObjMask,
    pending: Option<AppPending>,
}

impl AppState {
    fn new(slot: Slot) -> Self {
        Self {
            slot,
            seq: 0,
            held: ObjMask::EMPTY,
            taken: ObjMask::EMPTY,
            shade_epoch: Epoch::NONE,
            shade_mask: ObjMask::EMPTY,
            pending: None,
        }
    }

    fn enter_critical(&mut self, next: AppPending) -> Reply {
        self.seq = self.seq.wrapping_add(1);
        self.pending = Some(next);
        Reply::Op(Op::Store(WordIdx::seq(self.slot), self.seq))
    }

    fn exit_critical(&mut self, answer: Answer) -> Reply {
        self.seq = self.seq.wrapping_add(1);
        self.pending = Some(AppPending::Exit { answer });
        Reply::Op(Op::Store(WordIdx::seq(self.slot), self.seq))
    }

    fn finish_after_shade(&mut self, after: AfterShade) -> Reply {
        match after {
            AfterShade::ReadExit { val } => self.exit_critical(Answer::DoneValue(Some(val))),
            AfterShade::WritePut { obj, field, val } => {
                self.pending = Some(AppPending::WritePut);
                Reply::Op(Op::Put(obj, field, Some(val)))
            }
        }
    }

    fn handle_request(&mut self, req: Request) -> Reply {
        match req {
            Request::Read { obj, field } => {
                self.enter_critical(AppPending::ReadEnter { obj, field })
            }
            Request::Write { obj, field, val } => {
                self.enter_critical(AppPending::WriteEnter { obj, field, val })
            }
            Request::New => self.enter_critical(AppPending::NewEnter),
            Request::Drop { obj } => {
                if obj == ObjId::ROOT || !self.held.contains(obj) {
                    Reply::Answer(Answer::Done)
                } else {
                    self.held = self.held.remove(obj);
                    self.pending = Some(AppPending::DropStore);
                    Reply::Op(Op::Store(
                        WordIdx::held(self.slot),
                        pack_held(self.taken, self.held),
                    ))
                }
            }
            Request::Rest => Reply::Answer(Answer::Done),
            Request::AppInit { .. } | Request::CollectorInit { .. } | Request::Collect => {
                Reply::Answer(Answer::Done)
            }
        }
    }

    fn handle_reply(&mut self, line: &str) -> Reply {
        let Some(pending) = self.pending.take() else {
            return Reply::Answer(Answer::Done);
        };
        match pending {
            AppPending::ClaimSlot => {
                if let Some(slot) = parse_u32(line).and_then(Slot::from_raw) {
                    self.slot = slot;
                }
                Reply::Answer(Answer::Done)
            }
            AppPending::ReadEnter { obj, field } => {
                self.pending = Some(AppPending::ReadGet);
                Reply::Op(Op::Get(obj, field))
            }
            AppPending::ReadGet => {
                let Some(val) = parse_u32(line).and_then(ObjId::from_raw) else {
                    return self.exit_critical(Answer::DoneValue(None));
                };
                if val == ObjId::ROOT {
                    return self.exit_critical(Answer::DoneValue(Some(val)));
                }
                if self.held.contains(val) {
                    self.pending = Some(AppPending::ShadeLoadState {
                        after: AfterShade::ReadExit { val },
                        val,
                    });
                    Reply::Op(Op::Load(W_GC_STATE))
                } else {
                    self.held = self.held.insert(val);
                    self.pending = Some(AppPending::ReadHeldStored { val });
                    Reply::Op(Op::Store(
                        WordIdx::held(self.slot),
                        pack_held(self.taken, self.held),
                    ))
                }
            }
            AppPending::ReadHeldStored { val } => {
                self.pending = Some(AppPending::ShadeLoadState {
                    after: AfterShade::ReadExit { val },
                    val,
                });
                Reply::Op(Op::Load(W_GC_STATE))
            }
            AppPending::WriteEnter { obj, field, val } => match val {
                None => {
                    self.pending = Some(AppPending::WritePut);
                    Reply::Op(Op::Put(obj, field, None))
                }
                Some(v) if v == ObjId::ROOT => {
                    self.pending = Some(AppPending::WritePut);
                    Reply::Op(Op::Put(obj, field, Some(v)))
                }
                Some(v) => {
                    self.pending = Some(AppPending::ShadeLoadState {
                        after: AfterShade::WritePut { obj, field, val: v },
                        val: v,
                    });
                    Reply::Op(Op::Load(W_GC_STATE))
                }
            },
            AppPending::ShadeLoadState { after, val } => {
                let Some(raw) = parse_u32(line) else {
                    return self.finish_after_shade(after);
                };
                match GcState::decode(raw) {
                    GcState::Idle(_) => self.finish_after_shade(after),
                    GcState::Marking(ep) => {
                        let bit = ObjMask::singleton(val);
                        if ep != self.shade_epoch {
                            self.shade_epoch = ep;
                            self.shade_mask = bit;
                            self.pending = Some(AppPending::ShadeStoreMask {
                                after,
                                store_epoch: Some(ep),
                            });
                            Reply::Op(Op::Store(
                                WordIdx::shade_mask(self.slot),
                                u32::from(bit.raw()),
                            ))
                        } else if !self.shade_mask.contains(val) {
                            self.shade_mask = self.shade_mask.union(bit);
                            self.pending = Some(AppPending::ShadeStoreMask {
                                after,
                                store_epoch: None,
                            });
                            Reply::Op(Op::Store(
                                WordIdx::shade_mask(self.slot),
                                u32::from(self.shade_mask.raw()),
                            ))
                        } else {
                            self.finish_after_shade(after)
                        }
                    }
                }
            }
            AppPending::ShadeStoreMask { after, store_epoch } => match store_epoch {
                Some(ep) => {
                    self.pending = Some(AppPending::ShadeStoreEpoch { after });
                    Reply::Op(Op::Store(WordIdx::shade_epoch(self.slot), ep.raw()))
                }
                None => self.finish_after_shade(after),
            },
            AppPending::ShadeStoreEpoch { after } => self.finish_after_shade(after),
            AppPending::WritePut => self.exit_critical(Answer::Done),
            AppPending::NewEnter => {
                self.pending = Some(AppPending::NewTake);
                Reply::Op(Op::Take)
            }
            AppPending::NewTake => {
                let Some(obj) = parse_u32(line).and_then(ObjId::from_raw) else {
                    return self.exit_critical(Answer::DoneValue(None));
                };
                self.held = self.held.insert(obj);
                self.taken = self.taken.toggle(obj);
                self.pending = Some(AppPending::NewHeldStored { obj });
                Reply::Op(Op::Store(
                    WordIdx::held(self.slot),
                    pack_held(self.taken, self.held),
                ))
            }
            AppPending::NewHeldStored { obj } => self.exit_critical(Answer::DoneValue(Some(obj))),
            AppPending::Exit { answer } => Reply::Answer(answer),
            AppPending::DropStore => Reply::Answer(Answer::Done),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MarkCtx {
    epoch: Epoch,
    alloc_mask: ObjMask,
    marked: ObjMask,
    scanned: ObjMask,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum HandshakeAfter {
    StartMark(MarkCtx),
    FinalShade { ctx: MarkCtx, final_added: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HandshakeCtx {
    next_idx: u8,
    snaps: [u32; MAX_APPS],
    pending_mask: u8,
    after: HandshakeAfter,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CollectPhase {
    ReadTaken {
        idx: u8,
        epoch: Epoch,
    },
    BarrierOn {
        ctx: MarkCtx,
    },
    HandshakeLoad {
        hs: HandshakeCtx,
    },
    HandshakePaused {
        hs: HandshakeCtx,
    },
    HandshakePoll {
        hs: HandshakeCtx,
        poll_idx: u8,
    },
    DrainHeld {
        ctx: MarkCtx,
        idx: u8,
        progress: bool,
    },
    DrainShadeEpoch {
        ctx: MarkCtx,
        idx: u8,
        progress: bool,
    },
    DrainShadeMask {
        ctx: MarkCtx,
        idx: u8,
        progress: bool,
    },
    ScanField {
        ctx: MarkCtx,
        obj: ObjId,
        field: Field,
        progress: bool,
    },
    FinalHeld {
        ctx: MarkCtx,
        idx: u8,
        final_added: bool,
    },
    FinalShadeEpoch {
        ctx: MarkCtx,
        idx: u8,
        final_added: bool,
    },
    FinalShadeMask {
        ctx: MarkCtx,
        idx: u8,
        final_added: bool,
    },
    BarrierOff {
        to_free: ObjMask,
    },
    Sweep {
        remaining: ObjMask,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CollectorState {
    apps: u8,
    objects: u8,
    epoch: Epoch,
    known_free: ObjMask,
    last_taken: [ObjMask; MAX_APPS],
    pending: Option<CollectPhase>,
}

impl CollectorState {
    fn new(apps: u8, objects: u8) -> Self {
        Self {
            apps: apps.min(MAX_APPS_U8),
            objects: objects.min(MAX_OBJECTS),
            epoch: Epoch::NONE,
            known_free: ObjMask::all_non_root(objects.min(MAX_OBJECTS)),
            last_taken: [ObjMask::EMPTY; MAX_APPS],
            pending: None,
        }
    }

    fn first_pending(mask: u8, start: u8) -> Option<u8> {
        let mut idx = start;
        while idx < MAX_APPS_U8 {
            if (mask & (1u8 << idx)) != 0 {
                return Some(idx);
            }
            idx += 1;
        }
        None
    }

    fn start_handshake(&mut self, after: HandshakeAfter) -> Reply {
        let hs = HandshakeCtx {
            next_idx: 0,
            snaps: [0; MAX_APPS],
            pending_mask: 0,
            after,
        };
        if self.apps == 0 {
            self.finish_handshake(hs.after)
        } else {
            self.pending = Some(CollectPhase::HandshakeLoad { hs });
            Reply::Op(Op::Load(WordIdx::seq(Slot::from_index(0))))
        }
    }

    fn finish_handshake(&mut self, after: HandshakeAfter) -> Reply {
        match after {
            HandshakeAfter::StartMark(ctx) => {
                self.pending = Some(CollectPhase::DrainHeld {
                    ctx,
                    idx: 0,
                    progress: false,
                });
                Reply::Op(Op::Load(WordIdx::held(Slot::from_index(0))))
            }
            HandshakeAfter::FinalShade { ctx, final_added } => {
                self.pending = Some(CollectPhase::FinalShadeEpoch {
                    ctx,
                    idx: 0,
                    final_added,
                });
                Reply::Op(Op::Load(WordIdx::shade_epoch(Slot::from_index(0))))
            }
        }
    }

    fn advance_drain_or_scan(&mut self, ctx: MarkCtx, idx: u8, progress: bool) -> Reply {
        let next = idx + 1;
        if next < self.apps {
            self.pending = Some(CollectPhase::DrainHeld {
                ctx,
                idx: next,
                progress,
            });
            return Reply::Op(Op::Load(WordIdx::held(Slot::from_index(next))));
        }
        self.start_scan_or_finalize(ctx, progress)
    }

    fn start_scan_or_finalize(&mut self, ctx: MarkCtx, progress: bool) -> Reply {
        let unscanned = ctx.marked.difference(ctx.scanned);
        if let Some((obj, _)) = unscanned.pop_lowest() {
            let mut next_ctx = ctx;
            next_ctx.scanned = next_ctx.scanned.insert(obj);
            self.pending = Some(CollectPhase::ScanField {
                ctx: next_ctx,
                obj,
                field: Field::Zero,
                progress,
            });
            return Reply::Op(Op::Get(obj, Field::Zero));
        }
        if progress {
            self.pending = Some(CollectPhase::DrainHeld {
                ctx,
                idx: 0,
                progress: false,
            });
            return Reply::Op(Op::Load(WordIdx::held(Slot::from_index(0))));
        }
        self.pending = Some(CollectPhase::FinalHeld {
            ctx,
            idx: 0,
            final_added: false,
        });
        Reply::Op(Op::Load(WordIdx::held(Slot::from_index(0))))
    }

    fn advance_final_shade(&mut self, ctx: MarkCtx, idx: u8, final_added: bool) -> Reply {
        let next = idx + 1;
        if next < self.apps {
            self.pending = Some(CollectPhase::FinalShadeEpoch {
                ctx,
                idx: next,
                final_added,
            });
            return Reply::Op(Op::Load(WordIdx::shade_epoch(Slot::from_index(next))));
        }
        if final_added {
            self.start_scan_or_finalize(ctx, true)
        } else {
            let to_free = ctx.alloc_mask.difference(ctx.marked);
            self.pending = Some(CollectPhase::BarrierOff { to_free });
            Reply::Op(Op::Store(W_GC_STATE, GcState::Idle(ctx.epoch).encode()))
        }
    }

    fn handle_request(&mut self, req: Request) -> Reply {
        match req {
            Request::Collect => {
                self.epoch = self.epoch.next();
                let epoch = self.epoch;
                if self.apps == 0 {
                    Reply::Answer(Answer::Done)
                } else {
                    self.pending = Some(CollectPhase::ReadTaken { idx: 0, epoch });
                    Reply::Op(Op::Load(WordIdx::held(Slot::from_index(0))))
                }
            }
            Request::AppInit { .. }
            | Request::CollectorInit { .. }
            | Request::Read { .. }
            | Request::Write { .. }
            | Request::New
            | Request::Drop { .. }
            | Request::Rest => Reply::Answer(Answer::Done),
        }
    }

    fn handle_reply(&mut self, line: &str) -> Reply {
        let Some(phase) = self.pending.take() else {
            return Reply::Answer(Answer::Done);
        };
        match phase {
            CollectPhase::ReadTaken { idx, epoch } => {
                if let Some(raw) = parse_u32(line) {
                    let (taken, _held) = unpack_held(raw);
                    if let Some(prev) = self.last_taken.get_mut(usize::from(idx)) {
                        let flipped = ObjMask::from_raw(taken.raw() ^ prev.raw());
                        *prev = taken;
                        self.known_free = self.known_free.difference(flipped);
                    }
                }
                let next = idx + 1;
                if next < self.apps {
                    self.pending = Some(CollectPhase::ReadTaken { idx: next, epoch });
                    Reply::Op(Op::Load(WordIdx::held(Slot::from_index(next))))
                } else {
                    let alloc_mask = ObjMask::all(self.objects).difference(self.known_free);
                    let ctx = MarkCtx {
                        epoch,
                        alloc_mask,
                        marked: ObjMask::ROOT,
                        scanned: ObjMask::EMPTY,
                    };
                    self.pending = Some(CollectPhase::BarrierOn { ctx });
                    Reply::Op(Op::Store(W_GC_STATE, GcState::Marking(epoch).encode()))
                }
            }
            CollectPhase::BarrierOn { ctx } => self.start_handshake(HandshakeAfter::StartMark(ctx)),
            CollectPhase::HandshakeLoad { mut hs } => {
                let idx = hs.next_idx;
                if let Some(val) = parse_u32(line) {
                    if let Some(slot_snap) = hs.snaps.get_mut(usize::from(idx)) {
                        *slot_snap = val;
                    }
                    if (val & 1) == 1 {
                        hs.pending_mask |= 1u8 << idx;
                    }
                }
                let next = idx + 1;
                if next < self.apps {
                    hs.next_idx = next;
                    self.pending = Some(CollectPhase::HandshakeLoad { hs });
                    Reply::Op(Op::Load(WordIdx::seq(Slot::from_index(next))))
                } else if hs.pending_mask == 0 {
                    self.finish_handshake(hs.after)
                } else {
                    self.pending = Some(CollectPhase::HandshakePaused { hs });
                    Reply::Op(Op::Pause)
                }
            }
            CollectPhase::HandshakePaused { hs } => {
                if let Some(poll_idx) = Self::first_pending(hs.pending_mask, 0) {
                    self.pending = Some(CollectPhase::HandshakePoll { hs, poll_idx });
                    Reply::Op(Op::Load(WordIdx::seq(Slot::from_index(poll_idx))))
                } else {
                    self.finish_handshake(hs.after)
                }
            }
            CollectPhase::HandshakePoll { mut hs, poll_idx } => {
                if let Some(cur) = parse_u32(line)
                    && let Some(&snap) = hs.snaps.get(usize::from(poll_idx))
                    && cur != snap
                {
                    hs.pending_mask &= !(1u8 << poll_idx);
                }
                if hs.pending_mask == 0 {
                    self.finish_handshake(hs.after)
                } else if let Some(next_poll) = Self::first_pending(hs.pending_mask, poll_idx + 1) {
                    self.pending = Some(CollectPhase::HandshakePoll {
                        hs,
                        poll_idx: next_poll,
                    });
                    Reply::Op(Op::Load(WordIdx::seq(Slot::from_index(next_poll))))
                } else {
                    self.pending = Some(CollectPhase::HandshakePaused { hs });
                    Reply::Op(Op::Pause)
                }
            }
            CollectPhase::DrainHeld {
                mut ctx,
                idx,
                mut progress,
            } => {
                if let Some(raw) = parse_u32(line) {
                    let (_taken, held) = unpack_held(raw);
                    if !held.is_subset_of(ctx.marked) {
                        ctx.marked = ctx.marked.union(held);
                        progress = true;
                    }
                }
                self.pending = Some(CollectPhase::DrainShadeEpoch { ctx, idx, progress });
                Reply::Op(Op::Load(WordIdx::shade_epoch(Slot::from_index(idx))))
            }
            CollectPhase::DrainShadeEpoch { ctx, idx, progress } => {
                let matches = parse_u32(line).is_some_and(|raw| Epoch(raw) == ctx.epoch);
                if matches {
                    self.pending = Some(CollectPhase::DrainShadeMask { ctx, idx, progress });
                    Reply::Op(Op::Load(WordIdx::shade_mask(Slot::from_index(idx))))
                } else {
                    self.advance_drain_or_scan(ctx, idx, progress)
                }
            }
            CollectPhase::DrainShadeMask {
                mut ctx,
                idx,
                mut progress,
            } => {
                if let Some(raw) = parse_u32(line) {
                    let shade = ObjMask::from_raw(u16::try_from(raw & 0xFFFF).unwrap_or(0));
                    if !shade.is_subset_of(ctx.marked) {
                        ctx.marked = ctx.marked.union(shade);
                        progress = true;
                    }
                }
                self.advance_drain_or_scan(ctx, idx, progress)
            }
            CollectPhase::ScanField {
                mut ctx,
                obj,
                field,
                mut progress,
            } => {
                if let Some(child) = parse_u32(line).and_then(ObjId::from_raw)
                    && !ctx.marked.contains(child)
                {
                    ctx.marked = ctx.marked.insert(child);
                    progress = true;
                }
                match field {
                    Field::Zero => {
                        self.pending = Some(CollectPhase::ScanField {
                            ctx,
                            obj,
                            field: Field::One,
                            progress,
                        });
                        Reply::Op(Op::Get(obj, Field::One))
                    }
                    Field::One => self.start_scan_or_finalize(ctx, progress),
                }
            }
            CollectPhase::FinalHeld {
                mut ctx,
                idx,
                mut final_added,
            } => {
                if let Some(raw) = parse_u32(line) {
                    let (_taken, held) = unpack_held(raw);
                    if !held.is_subset_of(ctx.marked) {
                        ctx.marked = ctx.marked.union(held);
                        final_added = true;
                    }
                }
                let next = idx + 1;
                if next < self.apps {
                    self.pending = Some(CollectPhase::FinalHeld {
                        ctx,
                        idx: next,
                        final_added,
                    });
                    Reply::Op(Op::Load(WordIdx::held(Slot::from_index(next))))
                } else {
                    self.start_handshake(HandshakeAfter::FinalShade { ctx, final_added })
                }
            }
            CollectPhase::FinalShadeEpoch {
                ctx,
                idx,
                final_added,
            } => {
                let matches = parse_u32(line).is_some_and(|raw| Epoch(raw) == ctx.epoch);
                if matches {
                    self.pending = Some(CollectPhase::FinalShadeMask {
                        ctx,
                        idx,
                        final_added,
                    });
                    Reply::Op(Op::Load(WordIdx::shade_mask(Slot::from_index(idx))))
                } else {
                    self.advance_final_shade(ctx, idx, final_added)
                }
            }
            CollectPhase::FinalShadeMask {
                mut ctx,
                idx,
                mut final_added,
            } => {
                if let Some(raw) = parse_u32(line) {
                    let shade = ObjMask::from_raw(u16::try_from(raw & 0xFFFF).unwrap_or(0));
                    if !shade.is_subset_of(ctx.marked) {
                        ctx.marked = ctx.marked.union(shade);
                        final_added = true;
                    }
                }
                self.advance_final_shade(ctx, idx, final_added)
            }
            CollectPhase::BarrierOff { to_free } => {
                if let Some((obj, remaining)) = to_free.pop_lowest() {
                    self.known_free = self.known_free.insert(obj);
                    self.pending = Some(CollectPhase::Sweep { remaining });
                    Reply::Op(Op::Free(obj))
                } else {
                    Reply::Answer(Answer::Done)
                }
            }
            CollectPhase::Sweep { remaining } => {
                if let Some((obj, next_rem)) = remaining.pop_lowest() {
                    self.known_free = self.known_free.insert(obj);
                    self.pending = Some(CollectPhase::Sweep {
                        remaining: next_rem,
                    });
                    Reply::Op(Op::Free(obj))
                } else {
                    Reply::Answer(Answer::Done)
                }
            }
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
        let reply = match &mut self.role {
            Role::Uninit => match parse_request(line) {
                Some(Request::AppInit { .. }) => {
                    let mut app = AppState::new(Slot::from_index(0));
                    app.pending = Some(AppPending::ClaimSlot);
                    self.role = Role::App(app);
                    Reply::Op(Op::Add(W_SLOT_ALLOC, 1))
                }
                Some(Request::CollectorInit { apps, objects }) => {
                    self.role = Role::Collector(CollectorState::new(apps, objects));
                    Reply::Answer(Answer::Done)
                }
                _ => Reply::Answer(Answer::Done),
            },
            Role::App(app) => {
                if app.pending.is_some() {
                    app.handle_reply(line)
                } else if let Some(req) = parse_request(line) {
                    app.handle_request(req)
                } else {
                    Reply::Answer(Answer::Done)
                }
            }
            Role::Collector(col) => {
                if col.pending.is_some() {
                    col.handle_reply(line)
                } else if let Some(req) = parse_request(line) {
                    col.handle_request(req)
                } else {
                    Reply::Answer(Answer::Done)
                }
            }
        };
        reply.to_string()
    }
}

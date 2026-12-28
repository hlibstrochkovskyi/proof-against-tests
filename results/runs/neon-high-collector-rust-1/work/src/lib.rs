#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ObjectId(u8);

impl ObjectId {
    const ROOT: Self = Self(1);

    fn from_u8(value: u8) -> Option<Self> {
        if (1..=16).contains(&value) {
            Some(Self(value))
        } else {
            None
        }
    }

    fn get(self) -> u8 {
        self.0
    }

    fn bit(self) -> u16 {
        1u16 << (self.0 - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FieldValue {
    Null,
    Obj(ObjectId),
}

impl FieldValue {
    fn from_u8(value: u8) -> Option<Self> {
        if value == 0 {
            Some(Self::Null)
        } else {
            ObjectId::from_u8(value).map(Self::Obj)
        }
    }

    fn raw(self) -> u8 {
        match self {
            Self::Null => 0,
            Self::Obj(id) => id.get(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Zero,
    One,
}

impl Field {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Zero),
            1 => Some(Self::One),
            _ => None,
        }
    }

    fn raw(self) -> u8 {
        match self {
            Self::Zero => 0,
            Self::One => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct ObjSet(u16);

impl ObjSet {
    const EMPTY: Self = Self(0);
    const ROOT: Self = Self(1);

    fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    fn singleton(id: ObjectId) -> Self {
        Self(id.bit())
    }

    fn bits(self) -> u16 {
        self.0
    }

    fn insert(&mut self, id: ObjectId) {
        self.0 |= id.bit();
    }

    fn remove(&mut self, id: ObjectId) {
        self.0 &= !id.bit();
    }

    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn first(self) -> Option<ObjectId> {
        if self.0 == 0 {
            return None;
        }
        u8::try_from(self.0.trailing_zeros())
            .ok()
            .and_then(|z| ObjectId::from_u8(z + 1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AppSlot {
    S0,
    S1,
    S2,
    S3,
    S4,
}

impl AppSlot {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::S0),
            1 => Some(Self::S1),
            2 => Some(Self::S2),
            3 => Some(Self::S3),
            4 => Some(Self::S4),
            _ => None,
        }
    }

    fn index(self) -> u8 {
        match self {
            Self::S0 => 0,
            Self::S1 => 1,
            Self::S2 => 2,
            Self::S3 => 3,
            Self::S4 => 4,
        }
    }

    fn bit(self) -> u8 {
        1u8 << self.index()
    }

    fn next_wrapped(self) -> Self {
        match self {
            Self::S0 => Self::S1,
            Self::S1 => Self::S2,
            Self::S2 => Self::S3,
            Self::S3 => Self::S4,
            Self::S4 => Self::S0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct AppCount(u8);

impl AppCount {
    fn from_u8(value: u8) -> Option<Self> {
        if (1..=4).contains(&value) {
            Some(Self(value))
        } else {
            None
        }
    }

    fn get(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ObjectCount(u8);

impl ObjectCount {
    fn from_u8(value: u8) -> Option<Self> {
        if (4..=16).contains(&value) {
            Some(Self(value))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct SlotSet(u8);

impl SlotSet {
    const EMPTY: Self = Self(0);

    fn all_up_to(apps: AppCount) -> Self {
        let shift = apps.get() + 1;
        Self((1u8 << shift) - 1)
    }

    fn insert(&mut self, slot: AppSlot) {
        self.0 |= slot.bit();
    }

    fn remove(&mut self, slot: AppSlot) {
        self.0 &= !slot.bit();
    }

    fn contains(self, slot: AppSlot) -> bool {
        (self.0 & slot.bit()) != 0
    }

    fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    fn count(self) -> u8 {
        u8::try_from(self.0.count_ones()).unwrap_or(0)
    }

    fn first(self) -> Option<AppSlot> {
        if self.0 == 0 {
            return None;
        }
        u8::try_from(self.0.trailing_zeros())
            .ok()
            .and_then(AppSlot::from_u8)
    }

    fn next_after(self, cursor: AppSlot) -> Option<AppSlot> {
        let mut probe = cursor.next_wrapped();
        for _ in 0..5 {
            if self.contains(probe) {
                return Some(probe);
            }
            probe = probe.next_wrapped();
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bank {
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Epoch(u32);

impl Epoch {
    const ZERO: Self = Self(0);

    fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    fn bank(self) -> Bank {
        if (self.0 & 1) == 0 {
            Bank::Even
        } else {
            Bank::Odd
        }
    }

    fn ack_token(self) -> u32 {
        self.0.wrapping_shl(1) | 1
    }

    fn raw(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Word {
    GcEpoch,
    Ack(AppSlot),
    Held(AppSlot),
    Log(AppSlot, Bank),
}

impl Word {
    fn index(self) -> u8 {
        match self {
            Self::GcEpoch => 0,
            Self::Ack(slot) => 1 + slot.index() * 4,
            Self::Held(slot) => 2 + slot.index() * 4,
            Self::Log(slot, Bank::Even) => 3 + slot.index() * 4,
            Self::Log(slot, Bank::Odd) => 4 + slot.index() * 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct BankLogs {
    even: u32,
    odd: u32,
}

impl BankLogs {
    fn get(self, bank: Bank) -> u32 {
        match bank {
            Bank::Even => self.even,
            Bank::Odd => self.odd,
        }
    }

    fn set(&mut self, bank: Bank, value: u32) {
        match bank {
            Bank::Even => self.even = value,
            Bank::Odd => self.odd = value,
        }
    }
}

fn pack_log(shaded: ObjSet, alloced: ObjSet) -> u32 {
    u32::from(shaded.bits()) | (u32::from(alloced.bits()) << 16)
}

fn unpack_log(word: u32) -> (ObjSet, ObjSet) {
    let shaded = ObjSet::from_bits(u16::try_from(word & 0xFFFF).unwrap_or(0));
    let alloced = ObjSet::from_bits(u16::try_from(word >> 16).unwrap_or(0));
    (shaded, alloced)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Output {
    Load(Word),
    Store(Word, u32),
    Get(ObjectId, Field),
    Put(ObjectId, Field, FieldValue),
    Take,
    Free(ObjectId),
    Pause,
    Done,
    DoneVal(FieldValue),
    DoneObj(ObjectId),
}

impl Output {
    fn into_line(self) -> String {
        match self {
            Self::Load(word) => format!("load {}", word.index()),
            Self::Store(word, value) => format!("store {} {value}", word.index()),
            Self::Get(obj, field) => format!("get {} {}", obj.get(), field.raw()),
            Self::Put(obj, field, value) => {
                format!("put {} {} {}", obj.get(), field.raw(), value.raw())
            }
            Self::Take => "take".to_owned(),
            Self::Free(obj) => format!("free {}", obj.get()),
            Self::Pause => "pause".to_owned(),
            Self::Done => "done".to_owned(),
            Self::DoneVal(value) => format!("done {}", value.raw()),
            Self::DoneObj(obj) => format!("done {}", obj.get()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InitRequest {
    App {
        slot: AppSlot,
        apps: AppCount,
        objects: ObjectCount,
    },
    Collector {
        apps: AppCount,
        objects: ObjectCount,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppRequest {
    Read(ObjectId, Field),
    Write(ObjectId, Field, FieldValue),
    New,
    Drop(ObjectId),
    Rest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CollectorRequest {
    Collect,
}

fn parse_u8(token: Option<&str>) -> Option<u8> {
    token.and_then(|s| s.parse::<u8>().ok())
}

fn parse_u32(line: &str) -> Option<u32> {
    line.trim().parse::<u32>().ok()
}

fn parse_init(line: &str) -> Option<InitRequest> {
    let mut parts = line.split_whitespace();
    match parts.next()? {
        "app" => {
            let slot = AppSlot::from_u8(parse_u8(parts.next())?)?;
            let apps = AppCount::from_u8(parse_u8(parts.next())?)?;
            let objects = ObjectCount::from_u8(parse_u8(parts.next())?)?;
            if parts.next().is_some() {
                return None;
            }
            Some(InitRequest::App {
                slot,
                apps,
                objects,
            })
        }
        "collector" => {
            let apps = AppCount::from_u8(parse_u8(parts.next())?)?;
            let objects = ObjectCount::from_u8(parse_u8(parts.next())?)?;
            if parts.next().is_some() {
                return None;
            }
            Some(InitRequest::Collector { apps, objects })
        }
        _ => None,
    }
}

fn parse_app_request(line: &str) -> Option<AppRequest> {
    let mut parts = line.split_whitespace();
    match parts.next()? {
        "read" => {
            let obj = ObjectId::from_u8(parse_u8(parts.next())?)?;
            let field = Field::from_u8(parse_u8(parts.next())?)?;
            if parts.next().is_some() {
                return None;
            }
            Some(AppRequest::Read(obj, field))
        }
        "write" => {
            let obj = ObjectId::from_u8(parse_u8(parts.next())?)?;
            let field = Field::from_u8(parse_u8(parts.next())?)?;
            let value = FieldValue::from_u8(parse_u8(parts.next())?)?;
            if parts.next().is_some() {
                return None;
            }
            Some(AppRequest::Write(obj, field, value))
        }
        "new" => {
            if parts.next().is_some() {
                return None;
            }
            Some(AppRequest::New)
        }
        "drop" => {
            let obj = ObjectId::from_u8(parse_u8(parts.next())?)?;
            if parts.next().is_some() {
                return None;
            }
            Some(AppRequest::Drop(obj))
        }
        "rest" => {
            if parts.next().is_some() {
                return None;
            }
            Some(AppRequest::Rest)
        }
        _ => None,
    }
}

fn parse_collector_request(line: &str) -> Option<CollectorRequest> {
    if line.trim() == "collect" {
        Some(CollectorRequest::Collect)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AppReply {
    Done,
    DoneVal(FieldValue),
    DoneObj(ObjectId),
}

impl AppReply {
    fn into_output(self) -> Output {
        match self {
            Self::Done => Output::Done,
            Self::DoneVal(value) => Output::DoneVal(value),
            Self::DoneObj(obj) => Output::DoneObj(obj),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SyncStep {
    AfterLogStore,
    AfterHeldStore,
    WaitEpochLoad,
    AfterClearNewLog { new_epoch: Epoch },
    AfterAckStore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AppPhase {
    Idle,
    WaitGet,
    WaitPut { written: FieldValue },
    WaitTake,
    Syncing { step: SyncStep, reply: AppReply },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AppState {
    slot: AppSlot,
    held: ObjSet,
    held_published: ObjSet,
    epoch: Epoch,
    logs: BankLogs,
    phase: AppPhase,
}

impl AppState {
    fn new(slot: AppSlot) -> Self {
        Self {
            slot,
            held: ObjSet::ROOT,
            held_published: ObjSet::ROOT,
            epoch: Epoch::ZERO,
            logs: BankLogs::default(),
            phase: AppPhase::Idle,
        }
    }

    fn step(&mut self, line: &str) -> Output {
        match self.phase {
            AppPhase::Idle => self.start_request(line),
            AppPhase::WaitGet => {
                let value = parse_u8(Some(line.trim()))
                    .and_then(FieldValue::from_u8)
                    .unwrap_or(FieldValue::Null);
                let shaded = match value {
                    FieldValue::Null => ObjSet::EMPTY,
                    FieldValue::Obj(id) => {
                        self.held.insert(id);
                        if id == ObjectId::ROOT {
                            ObjSet::EMPTY
                        } else {
                            ObjSet::singleton(id)
                        }
                    }
                };
                self.begin_sync(shaded, ObjSet::EMPTY, AppReply::DoneVal(value))
            }
            AppPhase::WaitPut { written } => {
                let shaded = match written {
                    FieldValue::Null => ObjSet::EMPTY,
                    FieldValue::Obj(id) => {
                        if id == ObjectId::ROOT {
                            ObjSet::EMPTY
                        } else {
                            ObjSet::singleton(id)
                        }
                    }
                };
                self.begin_sync(shaded, ObjSet::EMPTY, AppReply::Done)
            }
            AppPhase::WaitTake => {
                let obj = parse_u8(Some(line.trim()))
                    .and_then(ObjectId::from_u8)
                    .unwrap_or(ObjectId::ROOT);
                self.held.insert(obj);
                let set = ObjSet::singleton(obj);
                self.begin_sync(set, set, AppReply::DoneObj(obj))
            }
            AppPhase::Syncing { step, reply } => self.continue_sync(step, reply, line),
        }
    }

    fn start_request(&mut self, line: &str) -> Output {
        let Some(request) = parse_app_request(line) else {
            return Output::Done;
        };
        match request {
            AppRequest::Read(obj, field) => {
                self.phase = AppPhase::WaitGet;
                Output::Get(obj, field)
            }
            AppRequest::Write(obj, field, value) => {
                self.phase = AppPhase::WaitPut { written: value };
                Output::Put(obj, field, value)
            }
            AppRequest::New => {
                self.phase = AppPhase::WaitTake;
                Output::Take
            }
            AppRequest::Drop(obj) => {
                if obj != ObjectId::ROOT {
                    self.held.remove(obj);
                }
                self.begin_sync(ObjSet::EMPTY, ObjSet::EMPTY, AppReply::Done)
            }
            AppRequest::Rest => self.begin_sync(ObjSet::EMPTY, ObjSet::EMPTY, AppReply::Done),
        }
    }

    fn begin_sync(&mut self, shaded: ObjSet, alloced: ObjSet, reply: AppReply) -> Output {
        let old_bank = self.epoch.bank();
        let extra = pack_log(shaded, alloced);
        let current = self.logs.get(old_bank);
        if (current & extra) != extra {
            let updated = current | extra;
            self.logs.set(old_bank, updated);
            self.phase = AppPhase::Syncing {
                step: SyncStep::AfterLogStore,
                reply,
            };
            return Output::Store(Word::Log(self.slot, old_bank), updated);
        }
        self.sync_held_or_epoch(reply)
    }

    fn sync_held_or_epoch(&mut self, reply: AppReply) -> Output {
        if self.held != self.held_published {
            self.held_published = self.held;
            self.phase = AppPhase::Syncing {
                step: SyncStep::AfterHeldStore,
                reply,
            };
            return Output::Store(Word::Held(self.slot), u32::from(self.held.bits()));
        }
        self.phase = AppPhase::Syncing {
            step: SyncStep::WaitEpochLoad,
            reply,
        };
        Output::Load(Word::GcEpoch)
    }

    fn continue_sync(&mut self, step: SyncStep, reply: AppReply, line: &str) -> Output {
        match step {
            SyncStep::AfterLogStore => self.sync_held_or_epoch(reply),
            SyncStep::AfterHeldStore => {
                self.phase = AppPhase::Syncing {
                    step: SyncStep::WaitEpochLoad,
                    reply,
                };
                Output::Load(Word::GcEpoch)
            }
            SyncStep::WaitEpochLoad => {
                let observed = Epoch(parse_u32(line).unwrap_or(self.epoch.raw()));
                if observed == self.epoch {
                    self.phase = AppPhase::Idle;
                    return reply.into_output();
                }
                let new_bank = observed.bank();
                if self.logs.get(new_bank) != 0 {
                    self.logs.set(new_bank, 0);
                    self.phase = AppPhase::Syncing {
                        step: SyncStep::AfterClearNewLog {
                            new_epoch: observed,
                        },
                        reply,
                    };
                    return Output::Store(Word::Log(self.slot, new_bank), 0);
                }
                self.epoch = observed;
                self.phase = AppPhase::Syncing {
                    step: SyncStep::AfterAckStore,
                    reply,
                };
                Output::Store(Word::Ack(self.slot), observed.ack_token())
            }
            SyncStep::AfterClearNewLog { new_epoch } => {
                self.epoch = new_epoch;
                self.phase = AppPhase::Syncing {
                    step: SyncStep::AfterAckStore,
                    reply,
                };
                Output::Store(Word::Ack(self.slot), new_epoch.ack_token())
            }
            SyncStep::AfterAckStore => {
                self.phase = AppPhase::Idle;
                reply.into_output()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EpochPurpose {
    StartCollect,
    CheckShaded { marked: ObjSet, scanned: ObjSet },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CollectorPhase {
    Idle,
    WaitEpochStore {
        old_bank: Bank,
        purpose: EpochPurpose,
    },
    WaitEpochPause {
        old_bank: Bank,
        acked: SlotSet,
        candidates: SlotSet,
        cursor: AppSlot,
        purpose: EpochPurpose,
    },
    WaitAckLoad {
        old_bank: Bank,
        acked: SlotSet,
        candidates: SlotSet,
        cursor: AppSlot,
        purpose: EpochPurpose,
    },
    ReadLogs {
        old_bank: Bank,
        remaining: SlotSet,
        shaded: ObjSet,
        alloced: ObjSet,
        purpose: EpochPurpose,
    },
    ReadHeld {
        remaining: SlotSet,
        marked: ObjSet,
    },
    ScanField {
        obj: ObjectId,
        field: Field,
        marked: ObjSet,
        scanned: ObjSet,
    },
    WaitFree {
        to_free: ObjSet,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CollectorState {
    apps: AppCount,
    epoch: Epoch,
    allocated: ObjSet,
    active_slots: Option<SlotSet>,
    phase: CollectorPhase,
}

impl CollectorState {
    fn new(apps: AppCount) -> Self {
        Self {
            apps,
            epoch: Epoch::ZERO,
            allocated: ObjSet::ROOT,
            active_slots: None,
            phase: CollectorPhase::Idle,
        }
    }

    fn step(&mut self, line: &str) -> Output {
        match self.phase {
            CollectorPhase::Idle => {
                let Some(CollectorRequest::Collect) = parse_collector_request(line) else {
                    return Output::Done;
                };
                self.begin_advance_epoch(EpochPurpose::StartCollect)
            }
            CollectorPhase::WaitEpochStore { old_bank, purpose } => {
                let candidates = self
                    .active_slots
                    .unwrap_or_else(|| SlotSet::all_up_to(self.apps));
                let cursor = candidates.first().unwrap_or(AppSlot::S0);
                self.phase = CollectorPhase::WaitEpochPause {
                    old_bank,
                    acked: SlotSet::EMPTY,
                    candidates,
                    cursor,
                    purpose,
                };
                Output::Pause
            }
            CollectorPhase::WaitEpochPause {
                old_bank,
                acked,
                candidates,
                cursor,
                purpose,
            } => {
                self.phase = CollectorPhase::WaitAckLoad {
                    old_bank,
                    acked,
                    candidates,
                    cursor,
                    purpose,
                };
                Output::Load(Word::Ack(cursor))
            }
            CollectorPhase::WaitAckLoad {
                old_bank,
                mut acked,
                candidates,
                cursor,
                purpose,
            } => {
                let seen = parse_u32(line).unwrap_or(0);
                if seen == self.epoch.ack_token() {
                    acked.insert(cursor);
                    if acked.count() == self.apps.get() {
                        if self.active_slots.is_none() {
                            self.active_slots = Some(acked);
                        }
                        return self.begin_read_logs(old_bank, acked, purpose);
                    }
                    let pending = candidates.difference(acked);
                    let next = pending.next_after(cursor).unwrap_or(cursor);
                    self.phase = CollectorPhase::WaitAckLoad {
                        old_bank,
                        acked,
                        candidates,
                        cursor: next,
                        purpose,
                    };
                    return Output::Load(Word::Ack(next));
                }
                let pending = candidates.difference(acked);
                let next = pending.next_after(cursor).unwrap_or(cursor);
                self.phase = CollectorPhase::WaitEpochPause {
                    old_bank,
                    acked,
                    candidates,
                    cursor: next,
                    purpose,
                };
                Output::Pause
            }
            CollectorPhase::ReadLogs {
                old_bank,
                mut remaining,
                mut shaded,
                mut alloced,
                purpose,
            } => {
                let word = parse_u32(line).unwrap_or(0);
                let (s, a) = unpack_log(word);
                shaded = shaded.union(s);
                alloced = alloced.union(a);
                if let Some(slot) = remaining.first() {
                    remaining.remove(slot);
                    self.phase = CollectorPhase::ReadLogs {
                        old_bank,
                        remaining,
                        shaded,
                        alloced,
                        purpose,
                    };
                    return Output::Load(Word::Log(slot, old_bank));
                }
                self.allocated = self.allocated.union(alloced);
                self.finish_advance_epoch(shaded, alloced, purpose)
            }
            CollectorPhase::ReadHeld {
                mut remaining,
                mut marked,
            } => {
                let word = parse_u32(line).unwrap_or(0);
                let held = ObjSet::from_bits(u16::try_from(word & 0xFFFF).unwrap_or(0));
                marked = marked.union(held);
                if self.allocated.difference(marked).is_empty() {
                    self.phase = CollectorPhase::Idle;
                    return Output::Done;
                }
                if let Some(slot) = remaining.first() {
                    remaining.remove(slot);
                    self.phase = CollectorPhase::ReadHeld { remaining, marked };
                    return Output::Load(Word::Held(slot));
                }
                self.step_trace(marked, ObjSet::EMPTY)
            }
            CollectorPhase::ScanField {
                obj,
                field,
                mut marked,
                scanned,
            } => {
                let value = parse_u8(Some(line.trim()))
                    .and_then(FieldValue::from_u8)
                    .unwrap_or(FieldValue::Null);
                if let FieldValue::Obj(id) = value {
                    marked.insert(id);
                }
                if self.allocated.difference(marked).is_empty() {
                    self.phase = CollectorPhase::Idle;
                    return Output::Done;
                }
                match field {
                    Field::Zero => {
                        self.phase = CollectorPhase::ScanField {
                            obj,
                            field: Field::One,
                            marked,
                            scanned,
                        };
                        Output::Get(obj, Field::One)
                    }
                    Field::One => self.step_trace(marked, scanned),
                }
            }
            CollectorPhase::WaitFree { to_free } => self.step_sweep(to_free),
        }
    }

    fn begin_advance_epoch(&mut self, purpose: EpochPurpose) -> Output {
        let old_bank = self.epoch.bank();
        self.epoch = self.epoch.next();
        self.phase = CollectorPhase::WaitEpochStore { old_bank, purpose };
        Output::Store(Word::GcEpoch, self.epoch.raw())
    }

    fn begin_read_logs(
        &mut self,
        old_bank: Bank,
        mut remaining: SlotSet,
        purpose: EpochPurpose,
    ) -> Output {
        if let Some(slot) = remaining.first() {
            remaining.remove(slot);
            self.phase = CollectorPhase::ReadLogs {
                old_bank,
                remaining,
                shaded: ObjSet::EMPTY,
                alloced: ObjSet::EMPTY,
                purpose,
            };
            Output::Load(Word::Log(slot, old_bank))
        } else {
            self.finish_advance_epoch(ObjSet::EMPTY, ObjSet::EMPTY, purpose)
        }
    }

    fn finish_advance_epoch(
        &mut self,
        shaded: ObjSet,
        alloced: ObjSet,
        purpose: EpochPurpose,
    ) -> Output {
        match purpose {
            EpochPurpose::StartCollect => {
                let marked = ObjSet::ROOT;
                if self.allocated.difference(marked).is_empty() {
                    self.phase = CollectorPhase::Idle;
                    return Output::Done;
                }
                let mut remaining = self.active_slots.unwrap_or(SlotSet::EMPTY);
                if let Some(slot) = remaining.first() {
                    remaining.remove(slot);
                    self.phase = CollectorPhase::ReadHeld { remaining, marked };
                    Output::Load(Word::Held(slot))
                } else {
                    self.step_trace(marked, ObjSet::EMPTY)
                }
            }
            EpochPurpose::CheckShaded {
                mut marked,
                scanned,
            } => {
                let new_marks = shaded.union(alloced).difference(marked);
                marked = marked.union(new_marks);
                if self.allocated.difference(marked).is_empty() {
                    self.phase = CollectorPhase::Idle;
                    return Output::Done;
                }
                if new_marks.is_empty() {
                    let to_free = self.allocated.difference(marked);
                    return self.step_sweep(to_free);
                }
                self.step_trace(marked, scanned)
            }
        }
    }

    fn step_trace(&mut self, marked: ObjSet, mut scanned: ObjSet) -> Output {
        if self.allocated.difference(marked).is_empty() {
            self.phase = CollectorPhase::Idle;
            return Output::Done;
        }
        let todo = marked.difference(scanned);
        if let Some(obj) = todo.first() {
            scanned.insert(obj);
            self.phase = CollectorPhase::ScanField {
                obj,
                field: Field::Zero,
                marked,
                scanned,
            };
            return Output::Get(obj, Field::Zero);
        }
        self.begin_advance_epoch(EpochPurpose::CheckShaded { marked, scanned })
    }

    fn step_sweep(&mut self, mut to_free: ObjSet) -> Output {
        if let Some(obj) = to_free.first() {
            to_free.remove(obj);
            self.allocated.remove(obj);
            self.phase = CollectorPhase::WaitFree { to_free };
            return Output::Free(obj);
        }
        self.phase = CollectorPhase::Idle;
        Output::Done
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Role {
    #[default]
    Uninitialized,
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
        let output = match &mut self.role {
            Role::Uninitialized => {
                if let Some(init) = parse_init(line) {
                    match init {
                        InitRequest::App {
                            slot,
                            apps: _,
                            objects: _,
                        } => {
                            self.role = Role::App(AppState::new(slot));
                        }
                        InitRequest::Collector { apps, objects: _ } => {
                            self.role = Role::Collector(CollectorState::new(apps));
                        }
                    }
                }
                Output::Done
            }
            Role::App(app) => app.step(line),
            Role::Collector(collector) => collector.step(line),
        };
        output.into_line()
    }
}

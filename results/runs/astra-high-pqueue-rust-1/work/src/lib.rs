use std::collections::VecDeque;
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Owner(u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Item(NonZeroU32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Operation {
    Put(Item),
    Take,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    owner: Owner,
    operation: Operation,
}

impl Entry {
    const ITEM_BITS: u32 = 20;

    fn encode(self) -> u32 {
        let payload = match self.operation {
            Operation::Put(item) => item.0.get(),
            Operation::Take => 0,
        };
        ((u32::from(self.owner.0) + 1) << Self::ITEM_BITS) | payload
    }

    fn decode(word: u32) -> Option<Self> {
        let owner = Owner(u8::try_from((word >> Self::ITEM_BITS).checked_sub(1)?).ok()?);
        let payload = word & ((1 << Self::ITEM_BITS) - 1);
        let operation = match NonZeroU32::new(payload) {
            Some(value) => Operation::Put(Item(value)),
            None => Operation::Take,
        };
        Some(Self { owner, operation })
    }
}

enum Input {
    Start(Owner),
    Request(Operation),
    Word(u32),
    Saved,
}

impl Input {
    fn parse(line: &str) -> Option<Self> {
        let mut tokens = line.split_whitespace();
        Some(match tokens.next()? {
            "start" => Self::Start(Owner(tokens.next()?.parse().ok()?)),
            "put" => Self::Request(Operation::Put(Item(tokens.next()?.parse().ok()?))),
            "take" => Self::Request(Operation::Take),
            "ok" => Self::Saved,
            word => Self::Word(word.parse().ok()?),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Reply {
    Put,
    Taken(Option<Item>),
}

impl Reply {
    fn value(self) -> u32 {
        match self {
            Self::Put | Self::Taken(None) => 0,
            Self::Taken(Some(item)) => item.0.get(),
        }
    }

    fn done(self) -> String {
        match self {
            Self::Put => "done".to_owned(),
            Self::Taken(_) => format!("done {}", self.value()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct History {
    count: u32,
    last: Option<Reply>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Scan {
    Recover(Owner, History),
    CatchUp(Entry),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    New,
    Idle(Owner),
    Reading(Scan),
    SavingPrefix(Scan),
    Appending(Entry),
    SavingEntry(Owner, Reply),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
    next_slot: u32,
    queue: VecDeque<Item>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match (self.phase, Input::parse(line)) {
            (Phase::New, Some(Input::Start(owner))) => {
                self.read(Scan::Recover(owner, History::default()))
            }
            (Phase::Idle(owner), Some(Input::Request(operation))) => {
                self.append(Entry { owner, operation })
            }
            (Phase::Appending(ours), Some(Input::Word(word))) => {
                if let Some(winner) = Entry::decode(word) {
                    self.apply(winner.operation);
                    self.read(Scan::CatchUp(ours))
                } else {
                    let slot = self.next_slot;
                    let reply = self.apply(ours.operation);
                    self.phase = Phase::SavingEntry(ours.owner, reply);
                    format!("save {slot}")
                }
            }
            (Phase::Reading(scan), Some(Input::Word(word))) => self.scan(scan, word),
            (Phase::SavingPrefix(scan), Some(Input::Saved)) => self.caught_up(scan),
            (Phase::SavingEntry(owner, reply), Some(Input::Saved)) => {
                self.phase = Phase::Idle(owner);
                reply.done()
            }
            _ => String::new(),
        }
    }

    fn apply(&mut self, operation: Operation) -> Reply {
        self.next_slot += 1;
        match operation {
            Operation::Put(item) => {
                self.queue.push_back(item);
                Reply::Put
            }
            Operation::Take => Reply::Taken(self.queue.pop_front()),
        }
    }

    fn append(&mut self, entry: Entry) -> String {
        self.phase = Phase::Appending(entry);
        format!("cas {} 0 {}", self.next_slot, entry.encode())
    }

    fn read(&mut self, scan: Scan) -> String {
        self.phase = Phase::Reading(scan);
        format!("load {}", self.next_slot)
    }

    fn scan(&mut self, mut scan: Scan, word: u32) -> String {
        if let Some(entry) = Entry::decode(word) {
            let reply = self.apply(entry.operation);
            if let Scan::Recover(owner, history) = &mut scan
                && entry.owner == *owner
            {
                history.count += 1;
                history.last = Some(reply);
            }
            self.read(scan)
        } else if let Some(tail) = self.next_slot.checked_sub(1) {
            self.phase = Phase::SavingPrefix(scan);
            format!("save {tail}")
        } else {
            self.caught_up(scan)
        }
    }

    fn caught_up(&mut self, scan: Scan) -> String {
        match scan {
            Scan::Recover(owner, history) => {
                self.phase = Phase::Idle(owner);
                format!(
                    "ready {} {}",
                    history.count,
                    history.last.map_or(0, Reply::value)
                )
            }
            Scan::CatchUp(entry) => self.append(entry),
        }
    }
}

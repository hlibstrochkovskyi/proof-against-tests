#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Access {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Thread(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Queue(u32);

impl Queue {
    fn append(self, id: Thread, access: Access) -> Self {
        let tag = match access {
            Access::Read => 0,
            Access::Write => 8,
        };
        Self(self.0 << 4 | tag | id.0)
    }

    fn split(self, id: Thread) -> (Self, Self, u32) {
        let mut prefix = self.0;
        let mut bits = 0;
        while prefix != 0 && prefix & 7 != id.0 {
            bits += 4;
            prefix >>= 4;
        }
        (Self(prefix >> 4), Self(self.0 & ((1 << bits) - 1)), bits)
    }

    fn blocks(self, access: Access) -> bool {
        match access {
            Access::Read => self.0 & 0x0088_8888 != 0,
            Access::Write => self.0 != 0,
        }
    }

    fn read(value: &str) -> Self {
        Self(value.parse().unwrap_or_default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Exit {
    Unlock,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Change {
    Join(Access),
    Leave(Exit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Idle,
    Load(Change),
    Compare(Change, Queue, Queue),
    Sleeping(Access),
    Recheck(Access),
    Waking(Exit),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine(Option<(Thread, Phase)>);

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let Some((id, phase)) = self.0 else {
            let number = line
                .strip_prefix("thread ")
                .and_then(|s| s.parse().ok())
                .unwrap_or_default();
            self.0 = Some((Thread(number), Phase::Idle));
            return "done".into();
        };
        let (next, output) = match phase {
            Phase::Idle => {
                let change = match line {
                    "lock_read" => Change::Join(Access::Read),
                    "lock_write" => Change::Join(Access::Write),
                    _ => Change::Leave(Exit::Unlock),
                };
                (Phase::Load(change), "load 0".into())
            }
            Phase::Load(change) => compare(id, change, Queue::read(line)),
            Phase::Compare(change, old, new) => {
                let seen = Queue::read(line);
                if seen == old {
                    match change {
                        Change::Join(access) => admit(id, access, new),
                        Change::Leave(exit) if new.0 != 0 => {
                            (Phase::Waking(exit), "wake 0 6".into())
                        }
                        Change::Leave(exit) => finish(exit),
                    }
                } else {
                    compare(id, change, seen)
                }
            }
            Phase::Sleeping(access) => {
                let next = if line == "cancel" {
                    Phase::Load(Change::Leave(Exit::Cancel))
                } else {
                    Phase::Recheck(access)
                };
                (next, "load 0".into())
            }
            Phase::Recheck(access) => admit(id, access, Queue::read(line)),
            Phase::Waking(exit) => finish(exit),
        };
        self.0 = Some((id, next));
        output
    }
}

fn compare(id: Thread, change: Change, old: Queue) -> (Phase, String) {
    let new = match change {
        Change::Join(access) => old.append(id, access),
        Change::Leave(_) => {
            let (before, after, bits) = old.split(id);
            Queue(before.0 << bits | after.0)
        }
    };
    (
        Phase::Compare(change, old, new),
        format!("cas 0 {} {}", old.0, new.0),
    )
}

fn admit(id: Thread, access: Access, queue: Queue) -> (Phase, String) {
    if queue.split(id).0.blocks(access) {
        (Phase::Sleeping(access), format!("wait 0 {}", queue.0))
    } else {
        (Phase::Idle, "done".into())
    }
}

fn finish(exit: Exit) -> (Phase, String) {
    (
        Phase::Idle,
        match exit {
            Exit::Unlock => "done",
            Exit::Cancel => "gave_up",
        }
        .into(),
    )
}

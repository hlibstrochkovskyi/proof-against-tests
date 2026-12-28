use crate::memory::{Memory, SLOTS, claim, done, intent, slot};
use crate::word::{Claim, Done, Intent, Kind, Seq, Slot, Tag, ThreadId, Value};

enum Head {
    Empty { position: u32 },
    Front { position: u32, value: Value },
}

fn write_intent<M: Memory>(mem: &mut M, id: ThreadId, state: Intent) {
    let at = intent(id.raw());
    mem.store(at, state.encode());
    mem.save(at);
}

pub fn record<M: Memory>(mem: &mut M, id: ThreadId, outcome: Done) {
    let at = done(id.raw());
    mem.store(at, outcome.encode());
    mem.save(at);
}

fn first_free<M: Memory>(mem: &mut M) -> Option<u32> {
    (0..SLOTS).find(|&position| Slot::decode(mem.load(slot(position))) == Some(Slot::Empty))
}

fn head<M: Memory>(mem: &mut M) -> Option<Head> {
    for position in 0..SLOTS {
        let claimed = matches!(Claim::decode(mem.load(claim(position)))?, Claim::Taken(_));
        if claimed {
            continue;
        }
        return match Slot::decode(mem.load(slot(position)))? {
            Slot::Empty => Some(Head::Empty { position }),
            Slot::Full { value, .. } => Some(Head::Front { position, value }),
        };
    }
    None
}

pub fn put<M: Memory>(mem: &mut M, id: ThreadId, seq: Seq, value: Value) -> Option<()> {
    loop {
        let position = first_free(mem)?;
        if let Some(before) = position.checked_sub(1) {
            mem.save(slot(before));
        }
        write_intent(
            mem,
            id,
            Intent::Pending {
                seq,
                kind: Kind::Put,
                position,
            },
        );
        let filled = Slot::Full {
            tag: Tag::new(id, seq),
            value,
        };
        let seen = mem.cas(slot(position), Slot::Empty.encode(), filled.encode());
        if seen == Slot::Empty.encode() {
            mem.save(slot(position));
            return Some(());
        }
    }
}

pub fn take<M: Memory>(mem: &mut M, id: ThreadId, seq: Seq) -> Option<u32> {
    loop {
        match head(mem)? {
            Head::Empty { position } => {
                if let Some(before) = position.checked_sub(1) {
                    mem.save(claim(before));
                }
                return Some(0);
            }
            Head::Front { position, value } => {
                mem.save(slot(position));
                if let Some(before) = position.checked_sub(1) {
                    mem.save(claim(before));
                }
                write_intent(
                    mem,
                    id,
                    Intent::Pending {
                        seq,
                        kind: Kind::Take,
                        position,
                    },
                );
                let taken = Claim::Taken(Tag::new(id, seq));
                let seen = mem.cas(claim(position), Claim::Free.encode(), taken.encode());
                if seen == Claim::Free.encode() {
                    mem.save(claim(position));
                    return Some(value.raw());
                }
            }
        }
    }
}

fn landed_put<M: Memory>(mem: &mut M, position: u32, tag: Tag) -> Option<u32> {
    let at = slot(position);
    let landed = matches!(
        Slot::decode(mem.load(at)),
        Some(Slot::Full { tag: found, .. }) if found == tag
    );
    mem.save(at);
    landed.then_some(0)
}

fn value_of(word: Option<Slot>) -> Option<u32> {
    match word {
        Some(Slot::Full { value, .. }) => Some(value.raw()),
        Some(Slot::Empty) | None => None,
    }
}

fn landed_take<M: Memory>(mem: &mut M, position: u32, tag: Tag) -> Option<u32> {
    let at = claim(position);
    let taken = Claim::decode(mem.load(at)) == Some(Claim::Taken(tag));
    mem.save(at);
    if !taken {
        return None;
    }
    let value_at = slot(position);
    let value = value_of(Slot::decode(mem.load(value_at)));
    mem.save(value_at);
    value
}

pub fn recover<M: Memory>(mem: &mut M, id: ThreadId) -> Option<Done> {
    let at = done(id.raw());
    let stored = Done::decode(mem.load(at));
    let mut state = stored;
    if let Intent::Pending {
        seq,
        kind,
        position,
    } = Intent::decode(mem.load(intent(id.raw())))?
        && seq.raw() == stored.count + 1
    {
        let tag = Tag::new(id, seq);
        let landed = match kind {
            Kind::Put => landed_put(mem, position, tag),
            Kind::Take => landed_take(mem, position, tag),
        };
        if let Some(last) = landed {
            state = Done {
                count: seq.raw(),
                last,
            };
        }
    }
    if state != stored {
        mem.store(at, state.encode());
    }
    mem.save(at);
    Some(state)
}

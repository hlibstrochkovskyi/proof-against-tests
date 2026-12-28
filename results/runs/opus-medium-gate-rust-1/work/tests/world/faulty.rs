use super::Program;
use solution::Machine;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    BelievesEveryCas,
    ForgetsWake,
    ForgetsSignal,
    JumpsQueue,
    ReadsLikeAWriter,
    Spins,
    AlwaysWakes,
    IgnoresCancel,
}

#[derive(Clone, Debug, Hash)]
enum Memo {
    Nothing,
    Expects(String),
    Spinning,
    Unlocking,
    LastWake,
}

#[derive(Clone, Debug, Hash)]
pub struct Faulty {
    fault: Fault,
    memo: Memo,
    inner: Machine,
}

fn jump(old: u32, new: u32) -> u32 {
    let last = (0..6).rev().find(|k| new >> (4 * k) != 0).unwrap_or(0);
    let writer_owns = new & 1 == 1;
    if new <= old || last < 2 || !writer_owns {
        return new;
    }
    let (mine, before) = (new >> (4 * last) & 15, new >> (4 * (last - 1)) & 15);
    let kept = new & ((1 << (4 * (last - 1))) - 1);
    kept | mine << (4 * (last - 1)) | before << (4 * last)
}

impl Faulty {
    pub fn new(fault: Fault) -> Self {
        Self {
            fault,
            memo: Memo::Nothing,
            inner: Machine::new(),
        }
    }
}

impl Program for Faulty {
    fn answer(&mut self, line: &str) -> String {
        let memo = std::mem::replace(&mut self.memo, Memo::Nothing);
        let heard = match (self.fault, memo) {
            (_, Memo::Expects(old)) => old,
            (_, Memo::Spinning) => "woke".to_owned(),
            (_, Memo::LastWake) => return "done".to_owned(),
            (Fault::ReadsLikeAWriter, _) if line == "lock_read" => "lock_write".to_owned(),
            (Fault::IgnoresCancel, _) if line == "cancel" => "woke".to_owned(),
            (Fault::AlwaysWakes, Memo::Unlocking) => {
                self.memo = Memo::Unlocking;
                line.to_owned()
            }
            _ => line.to_owned(),
        };
        if line == "unlock" && self.fault == Fault::AlwaysWakes {
            self.memo = Memo::Unlocking;
        }
        let printed = self.inner.answer(&heard);
        let tokens: Vec<&str> = printed.split(' ').collect();
        match (self.fault, &tokens[..]) {
            (Fault::BelievesEveryCas, ["cas", _, old, _]) => {
                self.memo = Memo::Expects((*old).to_owned());
            }
            (Fault::ForgetsWake, ["wake", ..]) => return self.answer("0"),
            (Fault::ForgetsSignal, ["store", _, "1"]) => return self.answer("ok"),
            (Fault::JumpsQueue, ["cas", w, old, new]) => {
                let new = jump(old.parse().unwrap(), new.parse().unwrap());
                return format!("cas {w} {old} {new}");
            }
            (Fault::Spins, ["wait", w, _]) => {
                self.memo = Memo::Spinning;
                return format!("load {w}");
            }
            (Fault::AlwaysWakes, ["done"]) if matches!(self.memo, Memo::Unlocking) => {
                self.memo = Memo::LastWake;
                return "wake 7 1".to_owned();
            }
            _ => {}
        }
        printed
    }
}

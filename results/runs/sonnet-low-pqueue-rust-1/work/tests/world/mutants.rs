use super::Program;
use solution::Machine;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct BlindWrite {
    inner: Machine,
    swapped: Option<()>,
}

impl Program for BlindWrite {
    fn answer(&mut self, line: &str) -> String {
        let line = if self.swapped.take().is_some() {
            "0"
        } else {
            line
        };
        let out = self.inner.answer(line);
        if let ["cas", w, _, new] = out.split(' ').collect::<Vec<_>>().as_slice() {
            self.swapped = Some(());
            return format!("store {w} {new}");
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct NoSave {
    inner: Machine,
}

impl Program for NoSave {
    fn answer(&mut self, line: &str) -> String {
        let mut out = self.inner.answer(line);
        while out.starts_with("save ") {
            out = self.inner.answer("ok");
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct NoSaveOfPredecessor {
    inner: Machine,
    appended: bool,
}

impl Program for NoSaveOfPredecessor {
    fn answer(&mut self, line: &str) -> String {
        let mut out = self.inner.answer(line);
        if out.starts_with("save ") && !self.appended {
            out = self.inner.answer("ok");
        }
        self.appended = out.starts_with("cas ");
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Boastful {
    inner: Machine,
}

impl Program for Boastful {
    fn answer(&mut self, line: &str) -> String {
        let out = self.inner.answer(line);
        if let ["ready", k, r] = out.split(' ').collect::<Vec<_>>().as_slice()
            && let Ok(k) = k.parse::<u32>()
        {
            return format!("ready {} {r}", k + 1);
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Locked {
    inner: Machine,
    held: Lock,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
enum Lock {
    #[default]
    Free,
    Taking(String),
    Held,
    Releasing(String),
}

impl Program for Locked {
    fn answer(&mut self, line: &str) -> String {
        const TAKE: &str = "cas 1023 0 1";
        match std::mem::take(&mut self.held) {
            Lock::Taking(first) if line == "0" => {
                self.held = Lock::Held;
                first
            }
            Lock::Taking(first) => {
                self.held = Lock::Taking(first);
                TAKE.to_owned()
            }
            Lock::Releasing(last) => last,
            Lock::Free => {
                let out = self.inner.answer(line);
                if line.starts_with("put ") || line == "take" {
                    self.held = Lock::Taking(out);
                    return TAKE.to_owned();
                }
                out
            }
            Lock::Held => {
                let out = self.inner.answer(line);
                if out.starts_with("done") {
                    self.held = Lock::Releasing(out);
                    return "store 1023 0".to_owned();
                }
                self.held = Lock::Held;
                out
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct SaveHappy {
    inner: Machine,
    repeat: Option<(String, u8)>,
}

impl Program for SaveHappy {
    fn answer(&mut self, line: &str) -> String {
        if let Some((save, left)) = self.repeat.take()
            && left > 0
        {
            self.repeat = Some((save.clone(), left - 1));
            return save;
        }
        let out = self.inner.answer(line);
        if out.starts_with("save ") {
            self.repeat = Some((out.clone(), 10));
        }
        out
    }
}

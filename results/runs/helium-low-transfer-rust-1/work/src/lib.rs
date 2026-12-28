#[derive(Clone, Debug, PartialEq, Eq)]
struct Transfer {
    id: String,
    from: String,
    to: String,
    amount: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AccountRecord {
    balance: u64,
    pending: Vec<String>,
}

impl AccountRecord {
    fn parse(value: &str) -> Self {
        let mut parts = value.split(' ').filter(|part| !part.is_empty());
        let balance = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let pending = parts.map(str::to_owned).collect();
        Self { balance, pending }
    }

    fn format(&self) -> String {
        let mut out = self.balance.to_string();
        for id in &self.pending {
            out.push(' ');
            out.push_str(id);
        }
        out
    }

    fn contains(&self, id: &str) -> bool {
        self.pending.iter().any(|item| item == id)
    }

    fn with_added(&self, balance: u64, id: &str) -> Self {
        let mut pending = self.pending.clone();
        if !pending.iter().any(|item| item == id) {
            pending.push(id.to_owned());
        }
        Self { balance, pending }
    }

    fn with_removed(&self, id: &str) -> Self {
        let pending = self
            .pending
            .iter()
            .filter(|item| item.as_str() != id)
            .cloned()
            .collect();
        Self {
            balance: self.balance,
            pending,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum XferState {
    Debited,
    Done,
    Rejected,
}

impl XferState {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "debited" => Some(Self::Debited),
            "done" => Some(Self::Done),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Debited => "debited",
            Self::Done => "done",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    GetXfer,
    DebitGetFrom,
    DebitCasFrom,
    DebitCasXfer,
    RejectCasXfer,
    CreditGetTo { xfer_ver: u64 },
    CreditCasTo { xfer_ver: u64 },
    CreditCasXfer,
    CleanupGetFrom,
    CleanupCasFrom,
    CleanupGetTo,
    CleanupCasTo,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    xfer: Option<Transfer>,
    phase: Option<Phase>,
}

fn parse_begin(line: &str) -> Option<Transfer> {
    let mut parts = line.split(' ');
    let cmd = parts.next()?;
    if cmd != "begin" {
        return None;
    }
    let id = parts.next()?.to_owned();
    let from = parts.next()?.to_owned();
    let to = parts.next()?.to_owned();
    let amount = parts.next()?.parse::<u64>().ok()?;
    Some(Transfer {
        id,
        from,
        to,
        amount,
    })
}

fn parse_get_response(line: &str) -> Option<(u64, &str)> {
    let rest = line.strip_prefix("val ")?;
    let (ver_str, val) = rest.split_once(' ')?;
    let ver = ver_str.parse::<u64>().ok()?;
    Some((ver, val))
}

fn acct_key(name: &str) -> String {
    format!("acct:{name}")
}

fn xfer_key(id: &str) -> String {
    format!("xfer:{id}")
}

fn cmd_get(key: &str) -> String {
    format!("get {key}")
}

fn cmd_cas(key: &str, ver: u64, val: &str) -> String {
    format!("cas {key} {ver} {val}")
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let phase = self.phase.clone().unwrap_or(Phase::Idle);
        if phase == Phase::Idle {
            if let Some(xfer) = parse_begin(line) {
                let key = xfer_key(&xfer.id);
                self.xfer = Some(xfer);
                self.phase = Some(Phase::GetXfer);
                return cmd_get(&key);
            }
            return "reply rejected".to_owned();
        }

        let Some(xfer) = self.xfer.clone() else {
            self.phase = Some(Phase::Idle);
            return "reply rejected".to_owned();
        };

        match phase {
            Phase::Idle => "reply rejected".to_owned(),
            Phase::GetXfer => match parse_get_response(line) {
                None => {
                    self.phase = Some(Phase::DebitGetFrom);
                    cmd_get(&acct_key(&xfer.from))
                }
                Some((ver, val)) => match XferState::parse(val) {
                    Some(XferState::Rejected) => {
                        self.finish();
                        "reply rejected".to_owned()
                    }
                    Some(XferState::Done) => {
                        self.phase = Some(Phase::CleanupGetFrom);
                        cmd_get(&acct_key(&xfer.from))
                    }
                    Some(XferState::Debited) => {
                        self.phase = Some(Phase::CreditGetTo { xfer_ver: ver });
                        cmd_get(&acct_key(&xfer.to))
                    }
                    None => {
                        self.phase = Some(Phase::DebitGetFrom);
                        cmd_get(&acct_key(&xfer.from))
                    }
                },
            },
            Phase::DebitGetFrom => match parse_get_response(line) {
                None => {
                    self.phase = Some(Phase::GetXfer);
                    cmd_get(&xfer_key(&xfer.id))
                }
                Some((ver, val)) => {
                    let acct = AccountRecord::parse(val);
                    if acct.contains(&xfer.id) {
                        self.phase = Some(Phase::DebitCasXfer);
                        cmd_cas(&xfer_key(&xfer.id), 0, XferState::Debited.as_str())
                    } else if acct.balance < xfer.amount {
                        self.phase = Some(Phase::RejectCasXfer);
                        cmd_cas(&xfer_key(&xfer.id), 0, XferState::Rejected.as_str())
                    } else {
                        let new_bal = acct.balance.saturating_sub(xfer.amount);
                        let updated = acct.with_added(new_bal, &xfer.id);
                        self.phase = Some(Phase::DebitCasFrom);
                        cmd_cas(&acct_key(&xfer.from), ver, &updated.format())
                    }
                }
            },
            Phase::DebitCasFrom => {
                if line == "ok" {
                    self.phase = Some(Phase::DebitCasXfer);
                    cmd_cas(&xfer_key(&xfer.id), 0, XferState::Debited.as_str())
                } else {
                    self.phase = Some(Phase::GetXfer);
                    cmd_get(&xfer_key(&xfer.id))
                }
            }
            Phase::DebitCasXfer | Phase::CreditCasXfer => {
                self.phase = Some(Phase::GetXfer);
                cmd_get(&xfer_key(&xfer.id))
            }
            Phase::RejectCasXfer => {
                if line == "ok" {
                    self.finish();
                    "reply rejected".to_owned()
                } else {
                    self.phase = Some(Phase::GetXfer);
                    cmd_get(&xfer_key(&xfer.id))
                }
            }
            Phase::CreditGetTo { xfer_ver } => match parse_get_response(line) {
                None => {
                    self.phase = Some(Phase::GetXfer);
                    cmd_get(&xfer_key(&xfer.id))
                }
                Some((ver, val)) => {
                    let acct = AccountRecord::parse(val);
                    if acct.contains(&xfer.id) {
                        self.phase = Some(Phase::CreditCasXfer);
                        cmd_cas(&xfer_key(&xfer.id), xfer_ver, XferState::Done.as_str())
                    } else {
                        let new_bal = acct.balance.saturating_add(xfer.amount);
                        let updated = acct.with_added(new_bal, &xfer.id);
                        self.phase = Some(Phase::CreditCasTo { xfer_ver });
                        cmd_cas(&acct_key(&xfer.to), ver, &updated.format())
                    }
                }
            },
            Phase::CreditCasTo { xfer_ver } => {
                if line == "ok" {
                    self.phase = Some(Phase::CreditCasXfer);
                    cmd_cas(&xfer_key(&xfer.id), xfer_ver, XferState::Done.as_str())
                } else {
                    self.phase = Some(Phase::GetXfer);
                    cmd_get(&xfer_key(&xfer.id))
                }
            }
            Phase::CleanupGetFrom => match parse_get_response(line) {
                None => {
                    self.phase = Some(Phase::CleanupGetTo);
                    cmd_get(&acct_key(&xfer.to))
                }
                Some((ver, val)) => {
                    let acct = AccountRecord::parse(val);
                    if acct.contains(&xfer.id) {
                        let updated = acct.with_removed(&xfer.id);
                        self.phase = Some(Phase::CleanupCasFrom);
                        cmd_cas(&acct_key(&xfer.from), ver, &updated.format())
                    } else {
                        self.phase = Some(Phase::CleanupGetTo);
                        cmd_get(&acct_key(&xfer.to))
                    }
                }
            },
            Phase::CleanupCasFrom => {
                if line == "ok" {
                    self.phase = Some(Phase::CleanupGetTo);
                    cmd_get(&acct_key(&xfer.to))
                } else {
                    self.phase = Some(Phase::CleanupGetFrom);
                    cmd_get(&acct_key(&xfer.from))
                }
            }
            Phase::CleanupGetTo => match parse_get_response(line) {
                None => {
                    self.finish();
                    "reply done".to_owned()
                }
                Some((ver, val)) => {
                    let acct = AccountRecord::parse(val);
                    if acct.contains(&xfer.id) {
                        let updated = acct.with_removed(&xfer.id);
                        self.phase = Some(Phase::CleanupCasTo);
                        cmd_cas(&acct_key(&xfer.to), ver, &updated.format())
                    } else {
                        self.finish();
                        "reply done".to_owned()
                    }
                }
            },
            Phase::CleanupCasTo => {
                if line == "ok" {
                    self.finish();
                    "reply done".to_owned()
                } else {
                    self.phase = Some(Phase::CleanupGetTo);
                    cmd_get(&acct_key(&xfer.to))
                }
            }
        }
    }

    fn finish(&mut self) {
        self.xfer = None;
        self.phase = Some(Phase::Idle);
    }
}

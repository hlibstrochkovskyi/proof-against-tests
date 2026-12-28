use std::collections::BTreeSet;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct TransferId(String);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct AccountName(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Version(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Amount(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Balance(u64);

impl Balance {
    fn checked_sub(self, amount: Amount) -> Option<Self> {
        self.0.checked_sub(amount.0).map(Self)
    }

    fn saturating_add(self, amount: Amount) -> Self {
        Self(self.0.saturating_add(amount.0))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Transfer {
    id: TransferId,
    from: AccountName,
    to: AccountName,
    amount: Amount,
}

impl Transfer {
    fn xfer_key(&self) -> String {
        format!("xfer:{}", self.id.0)
    }

    fn src_key(&self) -> String {
        format!("acct:{}", self.from.0)
    }

    fn dst_key(&self) -> String {
        format!("acct:{}", self.to.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum TagKind {
    Debit,
    Reject,
    Credit,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Tag {
    kind: TagKind,
    id: TransferId,
}

impl Tag {
    fn debit(id: &TransferId) -> Self {
        Self {
            kind: TagKind::Debit,
            id: id.clone(),
        }
    }

    fn reject(id: &TransferId) -> Self {
        Self {
            kind: TagKind::Reject,
            id: id.clone(),
        }
    }

    fn credit(id: &TransferId) -> Self {
        Self {
            kind: TagKind::Credit,
            id: id.clone(),
        }
    }

    fn parse(token: &str) -> Option<Self> {
        let mut chars = token.chars();
        let prefix = chars.next()?;
        let kind = match prefix {
            'd' => TagKind::Debit,
            'r' => TagKind::Reject,
            'c' => TagKind::Credit,
            _ => return None,
        };
        let rest = chars.as_str();
        if rest.is_empty() {
            return None;
        }
        Some(Self {
            kind,
            id: TransferId(rest.to_owned()),
        })
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let prefix = match self.kind {
            TagKind::Debit => 'd',
            TagKind::Reject => 'r',
            TagKind::Credit => 'c',
        };
        write!(f, "{prefix}{}", self.id.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AccountRecord {
    balance: Balance,
    tags: BTreeSet<Tag>,
}

impl AccountRecord {
    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split(' ');
        let bal_str = parts.next()?;
        let balance = Balance(bal_str.parse::<u64>().ok()?);
        let mut tags = BTreeSet::new();
        for tok in parts {
            if !tok.is_empty()
                && let Some(tag) = Tag::parse(tok)
            {
                tags.insert(tag);
            }
        }
        Some(Self { balance, tags })
    }

    fn encode(&self) -> String {
        let mut out = self.balance.0.to_string();
        for tag in &self.tags {
            out.push(' ');
            out.push_str(&tag.to_string());
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum XferState {
    Debited,
    Credited,
    Done,
    Rejecting,
    Rejected,
}

impl XferState {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "debited" => Some(Self::Debited),
            "credited" => Some(Self::Credited),
            "done" => Some(Self::Done),
            "rejecting" => Some(Self::Rejecting),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Debited => "debited",
            Self::Credited => "credited",
            Self::Done => "done",
            Self::Rejecting => "rejecting",
            Self::Rejected => "rejected",
        }
    }
}

enum GetReply {
    None,
    Val(Version, String),
}

enum CasReply {
    Ok,
    Conflict,
}

fn parse_begin(line: &str) -> Option<Transfer> {
    let mut parts = line.split(' ');
    if parts.next()? != "begin" {
        return None;
    }
    let id = TransferId(parts.next()?.to_owned());
    let from = AccountName(parts.next()?.to_owned());
    let to = AccountName(parts.next()?.to_owned());
    let amount = Amount(parts.next()?.parse::<u64>().ok()?);
    if parts.next().is_some() {
        return None;
    }
    Some(Transfer {
        id,
        from,
        to,
        amount,
    })
}

fn parse_get_reply(line: &str) -> Option<GetReply> {
    if line == "none" {
        return Some(GetReply::None);
    }
    let rest = line.strip_prefix("val ")?;
    let (ver_str, val_str) = rest.split_once(' ')?;
    let ver = Version(ver_str.parse::<u64>().ok()?);
    Some(GetReply::Val(ver, val_str.to_owned()))
}

fn parse_cas_reply(line: &str) -> Option<CasReply> {
    match line {
        "ok" => Some(CasReply::Ok),
        "conflict" => Some(CasReply::Conflict),
        _ => None,
    }
}

fn cmd_get(key: &str) -> String {
    format!("get {key}")
}

fn cmd_cas(key: &str, ver: Version, val: &str) -> String {
    format!("cas {key} {} {val}", ver.0)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
enum Phase {
    #[default]
    Idle,
    ReadXfer(Transfer),
    ReadFromForDecision(Transfer),
    VerifyXferNone {
        transfer: Transfer,
        from_ver: Version,
        from_rec: AccountRecord,
    },
    WaitFromDecisionCas {
        transfer: Transfer,
        next_state: XferState,
    },
    WaitXferCas(Transfer),
    ReadToForCredit(Transfer),
    VerifyXferDebited {
        transfer: Transfer,
        to_ver: Version,
        to_rec: AccountRecord,
    },
    WaitToCreditCas {
        transfer: Transfer,
        xfer_ver: Version,
    },
    CleanRejectFrom {
        transfer: Transfer,
        xfer_ver: Version,
    },
    WaitCleanRejectCas {
        transfer: Transfer,
        xfer_ver: Version,
    },
    CleanDoneFrom {
        transfer: Transfer,
        xfer_ver: Version,
    },
    WaitCleanDoneFromCas {
        transfer: Transfer,
        xfer_ver: Version,
    },
    CleanDoneTo {
        transfer: Transfer,
        xfer_ver: Version,
    },
    WaitCleanDoneToCas {
        transfer: Transfer,
        xfer_ver: Version,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    phase: Phase,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let phase = std::mem::take(&mut self.phase);
        let (next_phase, out) = step(phase, line);
        self.phase = next_phase;
        out
    }
}

fn step(phase: Phase, line: &str) -> (Phase, String) {
    match phase {
        Phase::Idle => match parse_begin(line) {
            Some(transfer) => {
                let cmd = cmd_get(&transfer.xfer_key());
                (Phase::ReadXfer(transfer), cmd)
            }
            None => (Phase::Idle, "reply rejected".to_owned()),
        },
        Phase::ReadXfer(transfer) => handle_read_xfer(transfer, line),
        Phase::ReadFromForDecision(transfer) => match parse_get_reply(line) {
            Some(GetReply::Val(from_ver, raw)) => match AccountRecord::parse(&raw) {
                Some(from_rec) => {
                    let cmd = cmd_get(&transfer.xfer_key());
                    (
                        Phase::VerifyXferNone {
                            transfer,
                            from_ver,
                            from_rec,
                        },
                        cmd,
                    )
                }
                None => retry_read_xfer(transfer),
            },
            Some(GetReply::None) | None => retry_read_xfer(transfer),
        },
        Phase::VerifyXferNone {
            transfer,
            from_ver,
            from_rec,
        } => handle_verify_xfer_none(transfer, from_ver, from_rec, line),
        Phase::WaitFromDecisionCas {
            transfer,
            next_state,
        } => match parse_cas_reply(line) {
            Some(CasReply::Ok) => {
                let cmd = cmd_cas(&transfer.xfer_key(), Version(0), next_state.as_str());
                (Phase::WaitXferCas(transfer), cmd)
            }
            Some(CasReply::Conflict) | None => retry_read_xfer(transfer),
        },
        Phase::WaitXferCas(transfer) => retry_read_xfer(transfer),
        Phase::ReadToForCredit(transfer) => match parse_get_reply(line) {
            Some(GetReply::Val(to_ver, raw)) => match AccountRecord::parse(&raw) {
                Some(to_rec) => {
                    let cmd = cmd_get(&transfer.xfer_key());
                    (
                        Phase::VerifyXferDebited {
                            transfer,
                            to_ver,
                            to_rec,
                        },
                        cmd,
                    )
                }
                None => retry_read_xfer(transfer),
            },
            Some(GetReply::None) | None => retry_read_xfer(transfer),
        },
        Phase::VerifyXferDebited {
            transfer,
            to_ver,
            to_rec,
        } => handle_verify_xfer_debited(transfer, to_ver, to_rec, line),
        Phase::WaitToCreditCas { transfer, xfer_ver } => match parse_cas_reply(line) {
            Some(CasReply::Ok) => {
                let cmd = cmd_cas(&transfer.xfer_key(), xfer_ver, XferState::Credited.as_str());
                (Phase::WaitXferCas(transfer), cmd)
            }
            Some(CasReply::Conflict) | None => retry_read_xfer(transfer),
        },
        Phase::CleanRejectFrom { transfer, xfer_ver } => {
            handle_clean_reject_from(transfer, xfer_ver, line)
        }
        Phase::WaitCleanRejectCas { transfer, xfer_ver } => match parse_cas_reply(line) {
            Some(CasReply::Ok) => {
                let cmd = cmd_cas(&transfer.xfer_key(), xfer_ver, XferState::Rejected.as_str());
                (Phase::WaitXferCas(transfer), cmd)
            }
            Some(CasReply::Conflict) | None => retry_read_xfer(transfer),
        },
        Phase::CleanDoneFrom { transfer, xfer_ver } => {
            handle_clean_done_from(transfer, xfer_ver, line)
        }
        Phase::WaitCleanDoneFromCas { transfer, xfer_ver } => match parse_cas_reply(line) {
            Some(CasReply::Ok) => {
                let cmd = cmd_get(&transfer.dst_key());
                (Phase::CleanDoneTo { transfer, xfer_ver }, cmd)
            }
            Some(CasReply::Conflict) | None => retry_read_xfer(transfer),
        },
        Phase::CleanDoneTo { transfer, xfer_ver } => handle_clean_done_to(transfer, xfer_ver, line),
        Phase::WaitCleanDoneToCas { transfer, xfer_ver } => match parse_cas_reply(line) {
            Some(CasReply::Ok) => {
                let cmd = cmd_cas(&transfer.xfer_key(), xfer_ver, XferState::Done.as_str());
                (Phase::WaitXferCas(transfer), cmd)
            }
            Some(CasReply::Conflict) | None => retry_read_xfer(transfer),
        },
    }
}

fn retry_read_xfer(transfer: Transfer) -> (Phase, String) {
    let cmd = cmd_get(&transfer.xfer_key());
    (Phase::ReadXfer(transfer), cmd)
}

fn handle_read_xfer(transfer: Transfer, line: &str) -> (Phase, String) {
    match parse_get_reply(line) {
        Some(GetReply::None) => {
            let cmd = cmd_get(&transfer.src_key());
            (Phase::ReadFromForDecision(transfer), cmd)
        }
        Some(GetReply::Val(xfer_ver, raw)) => match XferState::parse(&raw) {
            Some(XferState::Done) => (Phase::Idle, "reply done".to_owned()),
            Some(XferState::Rejected) => (Phase::Idle, "reply rejected".to_owned()),
            Some(XferState::Debited) => {
                let cmd = cmd_get(&transfer.dst_key());
                (Phase::ReadToForCredit(transfer), cmd)
            }
            Some(XferState::Credited) => {
                let cmd = cmd_get(&transfer.src_key());
                (Phase::CleanDoneFrom { transfer, xfer_ver }, cmd)
            }
            Some(XferState::Rejecting) => {
                let cmd = cmd_get(&transfer.src_key());
                (Phase::CleanRejectFrom { transfer, xfer_ver }, cmd)
            }
            None => retry_read_xfer(transfer),
        },
        None => retry_read_xfer(transfer),
    }
}

fn handle_verify_xfer_none(
    transfer: Transfer,
    from_ver: Version,
    mut from_rec: AccountRecord,
    line: &str,
) -> (Phase, String) {
    match parse_get_reply(line) {
        Some(GetReply::None) => {
            let debit_tag = Tag::debit(&transfer.id);
            let reject_tag = Tag::reject(&transfer.id);
            if from_rec.tags.contains(&debit_tag) {
                let cmd = cmd_cas(
                    &transfer.xfer_key(),
                    Version(0),
                    XferState::Debited.as_str(),
                );
                return (Phase::WaitXferCas(transfer), cmd);
            }
            if from_rec.tags.contains(&reject_tag) {
                let cmd = cmd_cas(
                    &transfer.xfer_key(),
                    Version(0),
                    XferState::Rejecting.as_str(),
                );
                return (Phase::WaitXferCas(transfer), cmd);
            }
            if let Some(new_balance) = from_rec.balance.checked_sub(transfer.amount) {
                from_rec.balance = new_balance;
                from_rec.tags.insert(debit_tag);
                let cmd = cmd_cas(&transfer.src_key(), from_ver, &from_rec.encode());
                (
                    Phase::WaitFromDecisionCas {
                        transfer,
                        next_state: XferState::Debited,
                    },
                    cmd,
                )
            } else {
                from_rec.tags.insert(reject_tag);
                let cmd = cmd_cas(&transfer.src_key(), from_ver, &from_rec.encode());
                (
                    Phase::WaitFromDecisionCas {
                        transfer,
                        next_state: XferState::Rejecting,
                    },
                    cmd,
                )
            }
        }
        Some(GetReply::Val(_, _)) | None => handle_read_xfer(transfer, line),
    }
}

fn handle_verify_xfer_debited(
    transfer: Transfer,
    to_ver: Version,
    mut to_rec: AccountRecord,
    line: &str,
) -> (Phase, String) {
    match parse_get_reply(line) {
        Some(GetReply::Val(xfer_ver, ref raw))
            if XferState::parse(raw) == Some(XferState::Debited) =>
        {
            let credit_tag = Tag::credit(&transfer.id);
            if to_rec.tags.contains(&credit_tag) {
                let cmd = cmd_cas(&transfer.xfer_key(), xfer_ver, XferState::Credited.as_str());
                return (Phase::WaitXferCas(transfer), cmd);
            }
            to_rec.balance = to_rec.balance.saturating_add(transfer.amount);
            to_rec.tags.insert(credit_tag);
            let cmd = cmd_cas(&transfer.dst_key(), to_ver, &to_rec.encode());
            (Phase::WaitToCreditCas { transfer, xfer_ver }, cmd)
        }
        Some(GetReply::Val(_, _) | GetReply::None) | None => handle_read_xfer(transfer, line),
    }
}

fn handle_clean_reject_from(transfer: Transfer, xfer_ver: Version, line: &str) -> (Phase, String) {
    match parse_get_reply(line) {
        Some(GetReply::Val(from_ver, raw)) => match AccountRecord::parse(&raw) {
            Some(mut from_rec) => {
                let reject_tag = Tag::reject(&transfer.id);
                if from_rec.tags.remove(&reject_tag) {
                    let cmd = cmd_cas(&transfer.src_key(), from_ver, &from_rec.encode());
                    (Phase::WaitCleanRejectCas { transfer, xfer_ver }, cmd)
                } else {
                    let cmd = cmd_cas(&transfer.xfer_key(), xfer_ver, XferState::Rejected.as_str());
                    (Phase::WaitXferCas(transfer), cmd)
                }
            }
            None => retry_read_xfer(transfer),
        },
        Some(GetReply::None) | None => retry_read_xfer(transfer),
    }
}

fn handle_clean_done_from(transfer: Transfer, xfer_ver: Version, line: &str) -> (Phase, String) {
    match parse_get_reply(line) {
        Some(GetReply::Val(from_ver, raw)) => match AccountRecord::parse(&raw) {
            Some(mut from_rec) => {
                let debit_tag = Tag::debit(&transfer.id);
                if from_rec.tags.remove(&debit_tag) {
                    let cmd = cmd_cas(&transfer.src_key(), from_ver, &from_rec.encode());
                    (Phase::WaitCleanDoneFromCas { transfer, xfer_ver }, cmd)
                } else {
                    let cmd = cmd_get(&transfer.dst_key());
                    (Phase::CleanDoneTo { transfer, xfer_ver }, cmd)
                }
            }
            None => retry_read_xfer(transfer),
        },
        Some(GetReply::None) | None => retry_read_xfer(transfer),
    }
}

fn handle_clean_done_to(transfer: Transfer, xfer_ver: Version, line: &str) -> (Phase, String) {
    match parse_get_reply(line) {
        Some(GetReply::Val(to_ver, raw)) => match AccountRecord::parse(&raw) {
            Some(mut to_rec) => {
                let credit_tag = Tag::credit(&transfer.id);
                if to_rec.tags.remove(&credit_tag) {
                    let cmd = cmd_cas(&transfer.dst_key(), to_ver, &to_rec.encode());
                    (Phase::WaitCleanDoneToCas { transfer, xfer_ver }, cmd)
                } else {
                    let cmd = cmd_cas(&transfer.xfer_key(), xfer_ver, XferState::Done.as_str());
                    (Phase::WaitXferCas(transfer), cmd)
                }
            }
            None => retry_read_xfer(transfer),
        },
        Some(GetReply::None) | None => retry_read_xfer(transfer),
    }
}

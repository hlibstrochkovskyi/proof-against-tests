#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Debit,
    Credit,
    Reject,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    kind: Kind,
    id: String,
}

impl Mark {
    fn render(&self) -> String {
        let prefix = match self.kind {
            Kind::Debit => "d",
            Kind::Credit => "c",
            Kind::Reject => "r",
        };
        format!("{prefix}:{}", self.id)
    }

    fn parse(token: &str) -> Option<Self> {
        let (prefix, id) = token.split_once(':')?;
        let kind = match prefix {
            "d" => Kind::Debit,
            "c" => Kind::Credit,
            "r" => Kind::Reject,
            _ => return None,
        };
        Some(Self {
            kind,
            id: id.to_owned(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Account {
    version: u64,
    balance: u64,
    marks: Vec<Mark>,
}

impl Account {
    fn parse(version: u64, value: &str) -> Self {
        let mut tokens = value.split_whitespace();
        let balance = tokens.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        let marks = tokens.filter_map(Mark::parse).collect();
        Self {
            version,
            balance,
            marks,
        }
    }

    fn has(&self, kind: Kind, id: &str) -> bool {
        self.marks.iter().any(|m| m.kind == kind && m.id == id)
    }

    fn without(&self, kind: Kind, id: &str) -> Vec<Mark> {
        self.marks
            .iter()
            .filter(|m| !(m.kind == kind && m.id == id))
            .cloned()
            .collect()
    }

    fn plus(&self, kind: Kind, id: &str) -> Vec<Mark> {
        let mut marks = self.marks.clone();
        marks.push(Mark {
            kind,
            id: id.to_owned(),
        });
        marks
    }

    fn write(&self, name: &str, balance: u64, marks: &[Mark]) -> String {
        let value = marks.iter().fold(balance.to_string(), |acc, m| {
            format!("{acc} {}", m.render())
        });
        format!("cas acct:{name} {} {value}", self.version)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Rejected,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Rejected => "rejected",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        match word {
            "done" => Some(Self::Done),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Transfer {
    id: String,
    from: String,
    to: String,
    amount: u64,
}

enum Reply {
    Absent,
    Present { version: u64, value: String },
    Other,
}

fn parse_reply(line: &str) -> Reply {
    let mut parts = line.splitn(3, ' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("none"), None, None) => Reply::Absent,
        (Some("val"), Some(version), Some(value)) => match version.parse() {
            Ok(version) => Reply::Present {
                version,
                value: value.to_owned(),
            },
            Err(_) => Reply::Other,
        },
        _ => Reply::Other,
    }
}

fn read_account(line: &str) -> Account {
    match parse_reply(line) {
        Reply::Present { version, value } => Account::parse(version, &value),
        Reply::Absent | Reply::Other => Account::parse(0, ""),
    }
}

fn read_outcome(line: &str) -> Option<Outcome> {
    match parse_reply(line) {
        Reply::Present { value, .. } => Outcome::parse(&value),
        Reply::Absent | Reply::Other => None,
    }
}

fn parse_begin(line: &str) -> Option<Transfer> {
    let parts: Vec<&str> = line.split(' ').collect();
    match parts.as_slice() {
        ["begin", id, from, to, amount] => Some(Transfer {
            id: (*id).to_owned(),
            from: (*from).to_owned(),
            to: (*to).to_owned(),
            amount: amount.parse().ok()?,
        }),
        _ => None,
    }
}

enum Next {
    Write(String),
    Reply(Outcome),
}

fn create_xfer(id: &str, outcome: Outcome) -> String {
    format!("cas xfer:{id} 0 {}", outcome.word())
}

fn decide_open(t: &Transfer, from: &Account, to: &Account) -> String {
    let id = t.id.as_str();
    if from.has(Kind::Reject, id) {
        create_xfer(id, Outcome::Rejected)
    } else if from.has(Kind::Debit, id) {
        if to.has(Kind::Credit, id) {
            create_xfer(id, Outcome::Done)
        } else {
            let balance = to.balance.saturating_add(t.amount);
            to.write(&t.to, balance, &to.plus(Kind::Credit, id))
        }
    } else {
        match from.balance.checked_sub(t.amount) {
            Some(rest) => from.write(&t.from, rest, &from.plus(Kind::Debit, id)),
            None => from.write(&t.from, from.balance, &from.plus(Kind::Reject, id)),
        }
    }
}

fn decide_final(t: &Transfer, outcome: Outcome, from: &Account, to: &Account) -> Next {
    let id = t.id.as_str();
    match outcome {
        Outcome::Done => {
            if from.has(Kind::Debit, id) {
                Next::Write(from.write(&t.from, from.balance, &from.without(Kind::Debit, id)))
            } else if to.has(Kind::Credit, id) {
                Next::Write(to.write(&t.to, to.balance, &to.without(Kind::Credit, id)))
            } else {
                Next::Reply(Outcome::Done)
            }
        }
        Outcome::Rejected => {
            if from.has(Kind::Reject, id) {
                Next::Write(from.write(&t.from, from.balance, &from.without(Kind::Reject, id)))
            } else {
                Next::Reply(Outcome::Rejected)
            }
        }
    }
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    Busy {
        transfer: Transfer,
        step: Step,
    },
}

#[derive(Debug)]
enum Step {
    ReadFrom,
    ReadTo { from: Account },
    ReadXfer { from: Account, to: Account },
    ConfirmFrom { outcome: Outcome },
    ConfirmTo { outcome: Outcome, from: Account },
    Wrote,
}

#[derive(Debug, Default)]
pub struct Machine {
    state: State,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let state = std::mem::take(&mut self.state);
        let (next, out) = advance(state, line);
        self.state = next;
        out
    }
}

fn busy(transfer: Transfer, step: Step, out: String) -> (State, String) {
    (State::Busy { transfer, step }, out)
}

fn advance(state: State, line: &str) -> (State, String) {
    match state {
        State::Idle => match parse_begin(line) {
            Some(transfer) => {
                let out = format!("get acct:{}", transfer.from);
                busy(transfer, Step::ReadFrom, out)
            }
            None => (State::Idle, "-".to_owned()),
        },
        State::Busy { transfer, step } => match step {
            Step::ReadFrom => {
                let from = read_account(line);
                let out = format!("get acct:{}", transfer.to);
                busy(transfer, Step::ReadTo { from }, out)
            }
            Step::ReadTo { from } => {
                let to = read_account(line);
                let out = format!("get xfer:{}", transfer.id);
                busy(transfer, Step::ReadXfer { from, to }, out)
            }
            Step::ReadXfer { from, to } => {
                if let Some(outcome) = read_outcome(line) {
                    let out = format!("get acct:{}", transfer.from);
                    busy(transfer, Step::ConfirmFrom { outcome }, out)
                } else {
                    let command = decide_open(&transfer, &from, &to);
                    busy(transfer, Step::Wrote, command)
                }
            }
            Step::ConfirmFrom { outcome } => {
                let from = read_account(line);
                let out = format!("get acct:{}", transfer.to);
                busy(transfer, Step::ConfirmTo { outcome, from }, out)
            }
            Step::ConfirmTo { outcome, from } => {
                let to = read_account(line);
                match decide_final(&transfer, outcome, &from, &to) {
                    Next::Write(command) => busy(transfer, Step::Wrote, command),
                    Next::Reply(outcome) => (State::Idle, format!("reply {}", outcome.word())),
                }
            }
            Step::Wrote => {
                let out = format!("get acct:{}", transfer.from);
                busy(transfer, Step::ReadFrom, out)
            }
        },
    }
}

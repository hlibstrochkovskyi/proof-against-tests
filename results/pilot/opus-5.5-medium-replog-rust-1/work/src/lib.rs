use std::collections::{BTreeMap, BTreeSet};

pub const MAX_LOG: usize = 3000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct NodeId(usize);

impl NodeId {
    fn parse(text: &str, size: Size) -> Option<Self> {
        let id: usize = text.parse().ok()?;
        (1..=size.count()).contains(&id).then_some(Self(id))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Term(u64);

impl Term {
    fn parse(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }

    fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Value(String);

impl Value {
    fn parse(text: &str) -> Option<Self> {
        let valid =
            (1..=6).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric());
        valid.then(|| Self(text.to_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Entry {
    term: Term,
    value: Value,
}

impl Entry {
    fn encode(&self, out: &mut String) {
        out.push_str(&self.term.0.to_string());
        out.push('.');
        out.push_str(&self.value.0);
    }

    fn parse(text: &str) -> Option<Self> {
        let (term, value) = text.split_once('.')?;
        Some(Self {
            term: Term::parse(term)?,
            value: Value::parse(value)?,
        })
    }
}

fn encode_entries(entries: &[Entry], out: &mut String) {
    for (k, entry) in entries.iter().enumerate() {
        if k > 0 {
            out.push(',');
        }
        entry.encode(out);
    }
}

fn parse_entries(text: &str) -> Option<Vec<Entry>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    text.split(',').map(Entry::parse).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct LogPos {
    term: Term,
    index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Size {
    Three,
    Five,
}

impl Size {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "3" => Some(Self::Three),
            "5" => Some(Self::Five),
            _ => None,
        }
    }

    fn count(self) -> usize {
        match self {
            Self::Three => 3,
            Self::Five => 5,
        }
    }

    fn majority(self) -> usize {
        match self {
            Self::Three => 2,
            Self::Five => 3,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Durable {
    term: Term,
    voted: Option<NodeId>,
    log: Vec<Entry>,
}

impl Durable {
    fn last(&self) -> LogPos {
        LogPos {
            term: self.log.last().map_or(Term(0), |e| e.term),
            index: self.log.len(),
        }
    }

    fn term_at(&self, index: usize) -> Option<Term> {
        match index.checked_sub(1) {
            None => Some(Term(0)),
            Some(k) => self.log.get(k).map(|e| e.term),
        }
    }

    fn encode(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.term.0.to_string());
        out.push(':');
        out.push_str(&self.voted.map_or(0, |v| v.0).to_string());
        out.push(':');
        encode_entries(&self.log, &mut out);
        out
    }

    fn parse(text: &str, size: Size) -> Option<Self> {
        let mut parts = text.split(':');
        let term = Term::parse(parts.next()?)?;
        let voted = match parts.next()? {
            "0" => None,
            other => Some(NodeId::parse(other, size)?),
        };
        let log = parse_entries(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { term, voted, log })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AppendOutcome {
    Matched(usize),
    Mismatch { len: usize, commit: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Message {
    Vote {
        term: Term,
        last: LogPos,
    },
    VoteReply {
        term: Term,
        granted: bool,
        last: LogPos,
    },
    Append {
        term: Term,
        prev: LogPos,
        commit: usize,
        entries: Vec<Entry>,
    },
    AppendReply {
        term: Term,
        outcome: AppendOutcome,
    },
    TimeoutNow {
        term: Term,
    },
}

fn parse_flag(text: &str) -> Option<bool> {
    match text {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

impl Message {
    fn encode(&self) -> String {
        match self {
            Self::Vote { term, last } => format!("V:{}:{}:{}", term.0, last.index, last.term.0),
            Self::VoteReply {
                term,
                granted,
                last,
            } => format!(
                "R:{}:{}:{}:{}",
                term.0,
                flag(*granted),
                last.index,
                last.term.0
            ),
            Self::Append {
                term,
                prev,
                commit,
                entries,
            } => {
                let mut out = format!("A:{}:{}:{}:{}:", term.0, prev.index, prev.term.0, commit);
                encode_entries(entries, &mut out);
                out
            }
            Self::AppendReply { term, outcome } => match outcome {
                AppendOutcome::Matched(index) => format!("S:{}:1:{}:0", term.0, index),
                AppendOutcome::Mismatch { len, commit } => {
                    format!("S:{}:0:{}:{}", term.0, len, commit)
                }
            },
            Self::TimeoutNow { term } => format!("N:{}", term.0),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split(':').collect();
        let message = match parts.as_slice() {
            ["V", term, index, last_term] => Self::Vote {
                term: Term::parse(term)?,
                last: LogPos {
                    term: Term::parse(last_term)?,
                    index: index.parse().ok()?,
                },
            },
            ["R", term, granted, index, last_term] => Self::VoteReply {
                term: Term::parse(term)?,
                granted: parse_flag(granted)?,
                last: LogPos {
                    term: Term::parse(last_term)?,
                    index: index.parse().ok()?,
                },
            },
            ["A", term, index, prev_term, commit, entries] => Self::Append {
                term: Term::parse(term)?,
                prev: LogPos {
                    term: Term::parse(prev_term)?,
                    index: index.parse().ok()?,
                },
                commit: commit.parse().ok()?,
                entries: parse_entries(entries)?,
            },
            ["S", term, ok, a, b] => Self::AppendReply {
                term: Term::parse(term)?,
                outcome: if parse_flag(ok)? {
                    AppendOutcome::Matched(a.parse().ok()?)
                } else {
                    AppendOutcome::Mismatch {
                        len: a.parse().ok()?,
                        commit: b.parse().ok()?,
                    }
                },
            },
            ["N", term] => Self::TimeoutNow {
                term: Term::parse(term)?,
            },
            _ => return None,
        };
        Some(message)
    }
}

enum Request {
    Start { me: usize, size: Size, blob: String },
    Timeout,
    Beat,
    Recv { from: String, payload: String },
    Propose(Option<Value>),
    Unknown,
}

impl Request {
    fn parse(line: &str) -> Self {
        let parts: Vec<&str> = line.split(' ').collect();
        match parts.as_slice() {
            ["start", me, n, blob] => match (me.parse(), Size::parse(n)) {
                (Ok(me), Some(size)) => Self::Start {
                    me,
                    size,
                    blob: (*blob).to_owned(),
                },
                _ => Self::Unknown,
            },
            ["timeout"] => Self::Timeout,
            ["beat"] => Self::Beat,
            ["recv", from, payload] => Self::Recv {
                from: (*from).to_owned(),
                payload: (*payload).to_owned(),
            },
            ["propose", value] => Self::Propose(Value::parse(value)),
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Answer {
    Accept,
    Refuse,
}

#[derive(Default)]
struct Outbox {
    answer: Option<Answer>,
    persist: bool,
    sends: Vec<(NodeId, Message)>,
    commits: Vec<Value>,
}

impl Outbox {
    fn render(self, durable: Option<&Durable>) -> String {
        let mut actions: Vec<String> = Vec::new();
        match self.answer {
            Some(Answer::Accept) => actions.push("accept".to_owned()),
            Some(Answer::Refuse) => actions.push("refuse".to_owned()),
            None => {}
        }
        if self.persist
            && let Some(durable) = durable
        {
            actions.push(format!("persist {}", durable.encode()));
        }
        for (to, message) in self.sends {
            actions.push(format!("send {} {}", to.0, message.encode()));
        }
        for value in self.commits {
            actions.push(format!("commit {}", value.0));
        }
        if actions.is_empty() {
            "-".to_owned()
        } else {
            actions.join(";")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Progress {
    next: usize,
    matched: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Role {
    Follower {
        leader: Option<NodeId>,
    },
    Candidate {
        votes: BTreeSet<NodeId>,
        refused: BTreeMap<NodeId, LogPos>,
        nudged: bool,
    },
    Leader {
        peers: BTreeMap<NodeId, Progress>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Node {
    me: NodeId,
    size: Size,
    durable: Durable,
    commit: usize,
    role: Role,
    patience: Patience,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Patience(u8);

impl Patience {
    const AFTER_ELECTION: Self = Self(4);

    fn waiting(self) -> bool {
        self.0 > 0
    }

    fn tick(self) -> Self {
        Self(self.0.saturating_sub(1))
    }
}

impl Node {
    fn peers(&self) -> Vec<NodeId> {
        (1..=self.size.count())
            .map(NodeId)
            .filter(|&id| id != self.me)
            .collect()
    }

    fn observe_term(&mut self, term: Term, out: &mut Outbox) {
        if term > self.durable.term {
            self.durable.term = term;
            self.durable.voted = None;
            self.role = Role::Follower { leader: None };
            out.persist = true;
        }
    }

    fn commit_to(&mut self, target: usize, out: &mut Outbox) {
        let target = target.min(self.durable.log.len());
        while self.commit < target {
            if let Some(entry) = self.durable.log.get(self.commit) {
                out.commits.push(entry.value.clone());
            }
            self.commit += 1;
        }
    }

    fn campaign(&mut self, out: &mut Outbox) {
        self.durable.term = self.durable.term.next();
        self.durable.voted = Some(self.me);
        self.patience = Patience::AFTER_ELECTION;
        out.persist = true;
        self.role = Role::Candidate {
            votes: BTreeSet::from([self.me]),
            refused: BTreeMap::new(),
            nudged: false,
        };
        let vote = Message::Vote {
            term: self.durable.term,
            last: self.durable.last(),
        };
        for peer in self.peers() {
            out.sends.push((peer, vote.clone()));
        }
    }

    fn append_for(&self, progress: Progress) -> Message {
        let len = self.durable.log.len();
        let next = progress.next.clamp(1, len + 1);
        let prev_index = next - 1;
        let entries: Vec<Entry> = self
            .durable
            .log
            .iter()
            .skip(prev_index)
            .take(MAX_LOG)
            .cloned()
            .collect();
        Message::Append {
            term: self.durable.term,
            prev: LogPos {
                term: self.durable.term_at(prev_index).unwrap_or_default(),
                index: prev_index,
            },
            commit: self.commit,
            entries,
        }
    }

    fn broadcast_append(&self, out: &mut Outbox) {
        if let Role::Leader { peers } = &self.role {
            for (&peer, &progress) in peers {
                out.sends.push((peer, self.append_for(progress)));
            }
        }
    }

    fn timeout(&mut self, out: &mut Outbox) {
        if self.patience.waiting() {
            return;
        }
        match self.role {
            Role::Leader { .. } => {}
            Role::Follower { .. } | Role::Candidate { .. } => self.campaign(out),
        }
    }

    fn beat(&mut self, out: &mut Outbox) {
        self.patience = self.patience.tick();
        let last = self.durable.last();
        let term = self.durable.term;
        let peers = self.peers();
        match &mut self.role {
            Role::Leader { .. } => self.broadcast_append(out),
            Role::Candidate {
                votes,
                refused,
                nudged,
            } => {
                for peer in peers {
                    if !votes.contains(&peer) && !refused.contains_key(&peer) {
                        out.sends.push((peer, Message::Vote { term, last }));
                    }
                }
                let best = refused
                    .iter()
                    .filter(|(_, theirs)| **theirs > last)
                    .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)));
                if let Some((&peer, _)) = best
                    && !*nudged
                {
                    *nudged = true;
                    out.sends.push((peer, Message::TimeoutNow { term }));
                    self.patience = Patience::AFTER_ELECTION;
                }
            }
            Role::Follower { .. } => {}
        }
    }

    fn propose(&mut self, value: Option<Value>, out: &mut Outbox) {
        let is_leader = matches!(self.role, Role::Leader { .. });
        match value {
            Some(value) if is_leader && self.durable.log.len() < MAX_LOG => {
                out.answer = Some(Answer::Accept);
                self.durable.log.push(Entry {
                    term: self.durable.term,
                    value,
                });
                out.persist = true;
                self.broadcast_append(out);
            }
            Some(_) | None => out.answer = Some(Answer::Refuse),
        }
    }

    fn recv(&mut self, from: NodeId, message: Message, out: &mut Outbox) {
        match message {
            Message::Vote { term, last } => self.on_vote(from, term, last, out),
            Message::VoteReply {
                term,
                granted,
                last,
            } => self.on_vote_reply(from, term, granted, last, out),
            Message::Append {
                term,
                prev,
                commit,
                entries,
            } => self.on_append(from, term, prev, commit, entries, out),
            Message::AppendReply { term, outcome } => {
                self.on_append_reply(from, term, &outcome, out);
            }
            Message::TimeoutNow { term } => self.on_timeout_now(term, out),
        }
    }

    fn on_vote(&mut self, from: NodeId, term: Term, last: LogPos, out: &mut Outbox) {
        self.observe_term(term, out);
        let free = match self.durable.voted {
            None => true,
            Some(voted) => voted == from,
        };
        let current = term == self.durable.term;
        if current {
            self.patience = Patience::AFTER_ELECTION;
        }
        let granted = current && free && last >= self.durable.last();
        if granted && self.durable.voted.is_none() {
            self.durable.voted = Some(from);
            out.persist = true;
        }
        out.sends.push((
            from,
            Message::VoteReply {
                term: self.durable.term,
                granted,
                last: self.durable.last(),
            },
        ));
    }

    fn on_vote_reply(
        &mut self,
        from: NodeId,
        term: Term,
        granted: bool,
        last: LogPos,
        out: &mut Outbox,
    ) {
        self.observe_term(term, out);
        if term != self.durable.term {
            return;
        }
        let won = match &mut self.role {
            Role::Candidate { votes, refused, .. } => {
                if granted {
                    votes.insert(from);
                    refused.remove(&from);
                } else if !votes.contains(&from) {
                    refused.insert(from, last);
                }
                votes.len() >= self.size.majority()
            }
            Role::Follower { .. } | Role::Leader { .. } => false,
        };
        if won {
            let next = self.durable.log.len() + 1;
            let peers = self
                .peers()
                .into_iter()
                .map(|peer| (peer, Progress { next, matched: 0 }))
                .collect();
            self.role = Role::Leader { peers };
            self.broadcast_append(out);
        }
    }

    fn on_append(
        &mut self,
        from: NodeId,
        term: Term,
        prev: LogPos,
        leader_commit: usize,
        entries: Vec<Entry>,
        out: &mut Outbox,
    ) {
        self.observe_term(term, out);
        if term < self.durable.term {
            out.sends.push((
                from,
                Message::AppendReply {
                    term: self.durable.term,
                    outcome: AppendOutcome::Mismatch {
                        len: self.durable.log.len(),
                        commit: self.commit,
                    },
                },
            ));
            return;
        }
        match self.role {
            Role::Leader { .. } => return,
            Role::Follower { .. } | Role::Candidate { .. } => {
                self.role = Role::Follower { leader: Some(from) };
            }
        }
        if self.durable.term_at(prev.index) != Some(prev.term) {
            out.sends.push((
                from,
                Message::AppendReply {
                    term: self.durable.term,
                    outcome: AppendOutcome::Mismatch {
                        len: self.durable.log.len(),
                        commit: self.commit,
                    },
                },
            ));
            return;
        }
        let matched = prev.index.saturating_add(entries.len());
        for (index, entry) in (prev.index..).zip(entries) {
            match self.durable.log.get(index) {
                Some(existing) if existing.term == entry.term => {}
                Some(_) => {
                    self.durable.log.truncate(index);
                    self.durable.log.push(entry);
                    out.persist = true;
                }
                None => {
                    self.durable.log.push(entry);
                    out.persist = true;
                }
            }
        }
        out.sends.push((
            from,
            Message::AppendReply {
                term: self.durable.term,
                outcome: AppendOutcome::Matched(matched),
            },
        ));
        self.commit_to(leader_commit.min(matched), out);
    }

    fn on_append_reply(
        &mut self,
        from: NodeId,
        term: Term,
        outcome: &AppendOutcome,
        out: &mut Outbox,
    ) {
        self.observe_term(term, out);
        if term != self.durable.term {
            return;
        }
        let len = self.durable.log.len();
        let Role::Leader { peers } = &mut self.role else {
            return;
        };
        let Some(progress) = peers.get_mut(&from) else {
            return;
        };
        let resend = match *outcome {
            AppendOutcome::Matched(index) => {
                let index = index.min(len);
                progress.matched = progress.matched.max(index);
                progress.next = progress.next.max(index + 1);
                progress.matched < len
            }
            AppendOutcome::Mismatch {
                len: their_len,
                commit,
            } => {
                let hint = if their_len.saturating_add(1) < progress.next {
                    their_len.saturating_add(1)
                } else {
                    commit.saturating_add(1)
                };
                progress.next = hint
                    .min(progress.next.saturating_sub(1))
                    .max(progress.matched + 1);
                true
            }
        };
        let progress = *progress;
        if resend {
            out.sends.push((from, self.append_for(progress)));
        }
        self.advance_commit(out);
    }

    fn advance_commit(&mut self, out: &mut Outbox) {
        let Role::Leader { peers } = &self.role else {
            return;
        };
        let term = self.durable.term;
        let majority = self.size.majority();
        let target = (self.commit + 1..=self.durable.log.len())
            .rev()
            .find(|&index| {
                let replicas = 1 + peers.values().filter(|p| p.matched >= index).count();
                self.durable.term_at(index) == Some(term) && replicas >= majority
            });
        if let Some(target) = target {
            self.commit_to(target, out);
        }
    }

    fn on_timeout_now(&mut self, term: Term, out: &mut Outbox) {
        if term < self.durable.term {
            return;
        }
        self.observe_term(term, out);
        match self.role {
            Role::Leader { .. } | Role::Follower { leader: Some(_) } => {}
            Role::Follower { leader: None } | Role::Candidate { .. } => self.campaign(out),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Machine {
    node: Option<Node>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let mut out = Outbox::default();
        match Request::parse(line) {
            Request::Start { me, size, blob } => {
                self.node = (1..=size.count()).contains(&me).then(|| Node {
                    me: NodeId(me),
                    size,
                    durable: Durable::parse(&blob, size).unwrap_or_default(),
                    commit: 0,
                    patience: Patience::default(),
                    role: Role::Follower { leader: None },
                });
            }
            Request::Propose(value) => match &mut self.node {
                Some(node) => node.propose(value, &mut out),
                None => out.answer = Some(Answer::Refuse),
            },
            Request::Timeout => {
                if let Some(node) = &mut self.node {
                    node.timeout(&mut out);
                }
            }
            Request::Beat => {
                if let Some(node) = &mut self.node {
                    node.beat(&mut out);
                }
            }
            Request::Recv { from, payload } => {
                if let Some(node) = &mut self.node
                    && let Some(from) = NodeId::parse(&from, node.size)
                    && from != node.me
                    && let Some(message) = Message::parse(&payload)
                {
                    node.recv(from, message, &mut out);
                }
            }
            Request::Unknown => {}
        }
        out.render(self.node.as_ref().map(|n| &n.durable))
    }
}

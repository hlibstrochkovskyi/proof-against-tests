const NOTHING: &str = "-";
const BATCH: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    node: Option<Node>,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        match Request::parse(line) {
            None => NOTHING.to_owned(),
            Some(Request::Start { me, n, durable }) => {
                self.node = Some(Node::restore(me, n, durable));
                NOTHING.to_owned()
            }
            Some(request) => match self.node.as_mut() {
                Some(node) => node.step(request),
                None => NOTHING.to_owned(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Content {
    Noop,
    Value(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    term: u64,
    content: Content,
}

impl Entry {
    fn encode(&self) -> String {
        let content = match &self.content {
            Content::Noop => "-".to_owned(),
            Content::Value(value) => value.clone(),
        };
        format!("{}.{content}", self.term)
    }

    fn decode(text: &str) -> Option<Self> {
        let (term, content) = text.split_once('.')?;
        let content = match content {
            "-" => Content::Noop,
            value => Content::Value(value.to_owned()),
        };
        Some(Self {
            term: term.parse().ok()?,
            content,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Append {
    term: u64,
    prev_index: usize,
    prev_term: u64,
    commit: usize,
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Message {
    RequestVote {
        term: u64,
        last_index: usize,
        last_term: u64,
    },
    VoteReply {
        term: u64,
        granted: bool,
    },
    PreVote {
        term: u64,
        last_index: usize,
        last_term: u64,
    },
    PreVoteReply {
        term: u64,
        granted: bool,
    },
    AppendEntries(Append),
    AppendReply {
        term: u64,
        ok: bool,
        index: usize,
    },
}

fn flag(value: bool) -> u8 {
    u8::from(value)
}

fn unflag(text: &str) -> Option<bool> {
    match text {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn encode_entries(log: &[Entry]) -> String {
    log.iter().map(Entry::encode).collect::<Vec<_>>().join(",")
}

fn decode_entries(text: &str) -> Option<Vec<Entry>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    text.split(',').map(Entry::decode).collect()
}

impl Message {
    fn encode(&self) -> String {
        match self {
            Self::RequestVote {
                term,
                last_index,
                last_term,
            } => format!("rv:{term}:{last_index}:{last_term}"),
            Self::VoteReply { term, granted } => format!("rr:{term}:{}", flag(*granted)),
            Self::PreVote {
                term,
                last_index,
                last_term,
            } => format!("pv:{term}:{last_index}:{last_term}"),
            Self::PreVoteReply { term, granted } => format!("pr:{term}:{}", flag(*granted)),
            Self::AppendEntries(append) => format!(
                "ae:{}:{}:{}:{}:{}",
                append.term,
                append.prev_index,
                append.prev_term,
                append.commit,
                encode_entries(&append.entries)
            ),
            Self::AppendReply { term, ok, index } => {
                format!("ar:{term}:{}:{index}", flag(*ok))
            }
        }
    }

    fn decode(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split(':').collect();
        match parts.as_slice() {
            ["rv", term, last_index, last_term] => Some(Self::RequestVote {
                term: term.parse().ok()?,
                last_index: last_index.parse().ok()?,
                last_term: last_term.parse().ok()?,
            }),
            ["rr", term, granted] => Some(Self::VoteReply {
                term: term.parse().ok()?,
                granted: unflag(granted)?,
            }),
            ["pv", term, last_index, last_term] => Some(Self::PreVote {
                term: term.parse().ok()?,
                last_index: last_index.parse().ok()?,
                last_term: last_term.parse().ok()?,
            }),
            ["pr", term, granted] => Some(Self::PreVoteReply {
                term: term.parse().ok()?,
                granted: unflag(granted)?,
            }),
            ["ae", term, prev_index, prev_term, commit, entries] => {
                Some(Self::AppendEntries(Append {
                    term: term.parse().ok()?,
                    prev_index: prev_index.parse().ok()?,
                    prev_term: prev_term.parse().ok()?,
                    commit: commit.parse().ok()?,
                    entries: decode_entries(entries)?,
                }))
            }
            ["ar", term, ok, index] => Some(Self::AppendReply {
                term: term.parse().ok()?,
                ok: unflag(ok)?,
                index: index.parse().ok()?,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Durable {
    term: u64,
    voted: Option<u8>,
    log: Vec<Entry>,
}

impl Durable {
    fn decode(text: &str) -> Option<Self> {
        if text == NOTHING {
            return Some(Self::default());
        }
        let parts: Vec<&str> = text.split('_').collect();
        match parts.as_slice() {
            [term, voted, entries] => {
                let voted: u8 = voted.parse().ok()?;
                Some(Self {
                    term: term.parse().ok()?,
                    voted: (voted != 0).then_some(voted),
                    log: decode_entries(entries)?,
                })
            }
            _ => None,
        }
    }
}

fn encode_durable(term: u64, voted: Option<u8>, log: &[Entry]) -> String {
    format!("{term}_{}_{}", voted.unwrap_or(0), encode_entries(log))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Peer {
    id: u8,
    next: usize,
    matched: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    Follower,
    Candidate { votes: Vec<u8> },
    Leader { peers: Vec<Peer> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Accept,
    Refuse,
    Send { to: u8, message: Message },
    Commit(String),
}

enum Request {
    Start { me: u8, n: u8, durable: Durable },
    Timeout,
    Beat,
    Recv { from: u8, message: Message },
    Propose(String),
}

impl Request {
    fn parse(line: &str) -> Option<Self> {
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["start", me, n, durable] => Some(Self::Start {
                me: me.parse().ok()?,
                n: n.parse().ok()?,
                durable: Durable::decode(durable)?,
            }),
            ["timeout"] => Some(Self::Timeout),
            ["beat"] => Some(Self::Beat),
            ["recv", from, payload] => Some(Self::Recv {
                from: from.parse().ok()?,
                message: Message::decode(payload)?,
            }),
            ["propose", value] => Some(Self::Propose((*value).to_owned())),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    me: u8,
    n: u8,
    term: u64,
    voted: Option<u8>,
    log: Vec<Entry>,
    commit: usize,
    applied: usize,
    role: Role,
    dirty: bool,
    pending: Vec<Action>,
    heard: bool,
    quiet: usize,
    cooling: bool,
    pre: Option<Vec<u8>>,
}

impl Node {
    fn restore(me: u8, n: u8, durable: Durable) -> Self {
        Self {
            me,
            n,
            term: durable.term,
            voted: durable.voted,
            log: durable.log,
            commit: 0,
            applied: 0,
            role: Role::Follower,
            dirty: false,
            pending: Vec::new(),
            heard: false,
            quiet: 0,
            cooling: false,
            pre: None,
        }
    }

    fn step(&mut self, request: Request) -> String {
        match request {
            Request::Start { .. } => {}
            Request::Timeout => self.timeout(),
            Request::Beat => self.beat(),
            Request::Recv { from, message } => self.receive(from, message),
            Request::Propose(value) => self.propose(value),
        }
        self.render()
    }

    fn render(&mut self) -> String {
        let mut heads = Vec::new();
        let mut sends = Vec::new();
        let mut commits = Vec::new();
        for action in std::mem::take(&mut self.pending) {
            match action {
                Action::Accept => heads.push("accept".to_owned()),
                Action::Refuse => heads.push("refuse".to_owned()),
                Action::Send { to, message } => {
                    sends.push(format!("send {to} {}", message.encode()));
                }
                Action::Commit(value) => commits.push(format!("commit {value}")),
            }
        }
        if self.dirty {
            self.dirty = false;
            heads.push(format!(
                "persist {}",
                encode_durable(self.term, self.voted, &self.log)
            ));
        }
        heads.extend(sends);
        heads.extend(commits);
        if heads.is_empty() {
            NOTHING.to_owned()
        } else {
            heads.join(";")
        }
    }

    fn majority(&self) -> usize {
        usize::from(self.n) / 2 + 1
    }

    fn peers(&self) -> Vec<u8> {
        (1..=self.n).filter(|id| *id != self.me).collect()
    }

    fn is_leader(&self) -> bool {
        matches!(self.role, Role::Leader { .. })
    }

    fn last_index(&self) -> usize {
        self.log.len()
    }

    fn last_term(&self) -> u64 {
        self.term_at(self.log.len()).unwrap_or(0)
    }

    fn term_at(&self, index: usize) -> Option<u64> {
        if index == 0 {
            return Some(0);
        }
        self.log.get(index - 1).map(|entry| entry.term)
    }

    fn up_to_date(&self, last_index: usize, last_term: u64) -> bool {
        last_term > self.last_term()
            || (last_term == self.last_term() && last_index >= self.last_index())
    }

    fn send(&mut self, to: u8, message: Message) {
        self.pending.push(Action::Send { to, message });
    }

    fn adopt(&mut self, term: u64) {
        self.pre = None;
        self.term = term;
        self.voted = None;
        self.role = Role::Follower;
        self.dirty = true;
    }

    fn timeout(&mut self) {
        if self.is_leader() {
            return;
        }
        self.pre = Some(vec![self.me]);
        let message = Message::PreVote {
            term: self.term + 1,
            last_index: self.last_index(),
            last_term: self.last_term(),
        };
        for peer in self.peers() {
            self.send(peer, message.clone());
        }
    }

    fn campaign(&mut self) {
        self.pre = None;
        self.term += 1;
        self.voted = Some(self.me);
        self.role = Role::Candidate {
            votes: vec![self.me],
        };
        self.dirty = true;
        self.request_votes();
    }

    fn on_pre_vote(&mut self, from: u8, term: u64, last_index: usize, last_term: u64) {
        let granted = !self.is_leader() && !self.heard && self.up_to_date(last_index, last_term);
        self.send(from, Message::PreVoteReply { term, granted });
    }

    fn on_pre_vote_reply(&mut self, from: u8, term: u64, granted: bool) {
        if !granted || term != self.term + 1 {
            return;
        }
        let majority = self.majority();
        let Some(votes) = self.pre.as_mut() else {
            return;
        };
        if !votes.contains(&from) {
            votes.push(from);
        }
        if votes.len() >= majority {
            self.campaign();
        }
    }

    fn request_votes(&mut self) {
        let message = Message::RequestVote {
            term: self.term,
            last_index: self.last_index(),
            last_term: self.last_term(),
        };
        for peer in self.peers() {
            self.send(peer, message.clone());
        }
    }

    fn beat(&mut self) {
        if self.is_leader() {
            self.heard = false;
            self.quiet = 0;
            self.cooling = false;
            self.replicate();
            return;
        }
        if std::mem::take(&mut self.heard) {
            self.quiet = 0;
            self.cooling = false;
        } else {
            self.quiet += 1;
        }
        let patience = if self.cooling {
            usize::from(self.n) + usize::from(self.me)
        } else {
            usize::from(self.me)
        };
        if self.quiet >= patience {
            self.quiet = 0;
            self.cooling = true;
            self.timeout();
        }
    }

    fn replicate(&mut self) {
        let targets: Vec<(u8, usize)> = match &self.role {
            Role::Leader { peers } => peers.iter().map(|peer| (peer.id, peer.next)).collect(),
            Role::Candidate { .. } | Role::Follower => return,
        };
        for (id, next) in targets {
            let prev_index = next.saturating_sub(1);
            let prev_term = self.term_at(prev_index).unwrap_or(0);
            let entries: Vec<Entry> = self
                .log
                .iter()
                .skip(prev_index)
                .take(BATCH)
                .cloned()
                .collect();
            let append = Append {
                term: self.term,
                prev_index,
                prev_term,
                commit: self.commit,
                entries,
            };
            self.send(id, Message::AppendEntries(append));
        }
    }

    fn receive(&mut self, from: u8, message: Message) {
        match message {
            Message::RequestVote {
                term,
                last_index,
                last_term,
            } => self.on_vote(from, term, last_index, last_term),
            Message::VoteReply { term, granted } => self.on_vote_reply(from, term, granted),
            Message::PreVote {
                term,
                last_index,
                last_term,
            } => self.on_pre_vote(from, term, last_index, last_term),
            Message::PreVoteReply { term, granted } => {
                self.on_pre_vote_reply(from, term, granted);
            }
            Message::AppendEntries(append) => self.on_append(from, &append),
            Message::AppendReply { term, ok, index } => self.on_append_reply(from, term, ok, index),
        }
    }

    fn on_vote(&mut self, from: u8, term: u64, last_index: usize, last_term: u64) {
        if term > self.term {
            self.adopt(term);
        }
        let free = term == self.term && self.voted.is_none_or(|voted| voted == from);
        let fresh = self.up_to_date(last_index, last_term);
        let granted = free && fresh;
        if granted {
            self.voted = Some(from);
            self.dirty = true;
            self.heard = true;
        }
        self.send(
            from,
            Message::VoteReply {
                term: self.term,
                granted,
            },
        );
    }

    fn on_vote_reply(&mut self, from: u8, term: u64, granted: bool) {
        if term > self.term {
            self.adopt(term);
            return;
        }
        if term < self.term || !granted {
            return;
        }
        let majority = self.majority();
        let won = match &mut self.role {
            Role::Candidate { votes } => {
                if !votes.contains(&from) {
                    votes.push(from);
                }
                votes.len() >= majority
            }
            Role::Leader { .. } | Role::Follower => false,
        };
        if won {
            self.become_leader();
        }
    }

    fn become_leader(&mut self) {
        self.pre = None;
        let next = self.log.len() + 1;
        let peers = self
            .peers()
            .into_iter()
            .map(|id| Peer {
                id,
                next,
                matched: 0,
            })
            .collect();
        self.role = Role::Leader { peers };
        self.log.push(Entry {
            term: self.term,
            content: Content::Noop,
        });
        self.dirty = true;
        self.replicate();
    }

    fn on_append(&mut self, from: u8, append: &Append) {
        if append.term < self.term {
            self.send(
                from,
                Message::AppendReply {
                    term: self.term,
                    ok: false,
                    index: 0,
                },
            );
            return;
        }
        if append.term > self.term {
            self.adopt(append.term);
        }
        if self.is_leader() {
            return;
        }
        self.heard = true;
        self.role = Role::Follower;
        if let Err(hint) = self.consistent(append.prev_index, append.prev_term) {
            self.send(
                from,
                Message::AppendReply {
                    term: self.term,
                    ok: false,
                    index: hint,
                },
            );
            return;
        }
        self.merge(append.prev_index, &append.entries);
        let last_new = append.prev_index + append.entries.len();
        self.commit = self.commit.max(append.commit.min(last_new));
        self.send(
            from,
            Message::AppendReply {
                term: self.term,
                ok: true,
                index: last_new,
            },
        );
        self.apply_commits();
    }

    fn consistent(&self, prev_index: usize, prev_term: u64) -> Result<(), usize> {
        if prev_index > self.log.len() {
            return Err(self.log.len() + 1);
        }
        let mine = self.term_at(prev_index).unwrap_or(0);
        if mine == prev_term {
            return Ok(());
        }
        let mut first = prev_index;
        while first > 1 && self.term_at(first - 1) == Some(mine) {
            first -= 1;
        }
        Err(first)
    }

    fn merge(&mut self, prev_index: usize, entries: &[Entry]) {
        for (offset, entry) in entries.iter().enumerate() {
            let index = prev_index + offset + 1;
            if self
                .log
                .get(index - 1)
                .is_some_and(|existing| existing.term == entry.term)
            {
                continue;
            }
            self.log.truncate(index - 1);
            self.log.push(entry.clone());
            self.dirty = true;
        }
    }

    fn on_append_reply(&mut self, from: u8, term: u64, ok: bool, index: usize) {
        if term > self.term {
            self.adopt(term);
            return;
        }
        if term < self.term {
            return;
        }
        let len = self.log.len();
        let updated = match &mut self.role {
            Role::Leader { peers } => match peers.iter_mut().find(|peer| peer.id == from) {
                Some(peer) => {
                    if ok {
                        peer.matched = peer.matched.max(index);
                        peer.next = peer.matched + 1;
                    } else {
                        peer.next = index.clamp(1, len + 1);
                    }
                    ok
                }
                None => false,
            },
            Role::Candidate { .. } | Role::Follower => false,
        };
        if updated {
            self.advance_commit();
        }
    }

    fn advance_commit(&mut self) {
        let mut replicas: Vec<usize> = match &self.role {
            Role::Leader { peers } => peers.iter().map(|peer| peer.matched).collect(),
            Role::Candidate { .. } | Role::Follower => return,
        };
        replicas.push(self.log.len());
        let majority = self.majority();
        let mut commit = self.commit;
        for index in (self.commit + 1)..=self.log.len() {
            let holders = replicas.iter().filter(|matched| **matched >= index).count();
            if holders >= majority && self.term_at(index) == Some(self.term) {
                commit = index;
            }
        }
        self.commit = commit;
        self.apply_commits();
    }

    fn apply_commits(&mut self) {
        while self.applied < self.commit {
            if let Some(Entry {
                content: Content::Value(value),
                ..
            }) = self.log.get(self.applied)
            {
                self.pending.push(Action::Commit(value.clone()));
            }
            self.applied += 1;
        }
    }

    fn propose(&mut self, value: String) {
        if !self.is_leader() {
            self.pending.push(Action::Refuse);
            return;
        }
        self.pending.push(Action::Accept);
        self.log.push(Entry {
            term: self.term,
            content: Content::Value(value),
        });
        self.dirty = true;
    }
}

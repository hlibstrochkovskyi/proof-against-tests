use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct NodeId(u8);

impl NodeId {
    fn parse(token: &str) -> Option<Self> {
        let id = token.parse::<u8>().ok()?;
        if id == 0 { None } else { Some(Self(id)) }
    }

    fn as_u8(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Term(u64);

impl Term {
    fn zero() -> Self {
        Self(0)
    }

    fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    fn parse(token: &str) -> Option<Self> {
        token.parse::<u64>().ok().map(Self)
    }

    fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LogEntry {
    term: Term,
    value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Role {
    Follower,
    Candidate {
        votes: BTreeSet<NodeId>,
    },
    Leader {
        next_index: BTreeMap<NodeId, usize>,
        match_index: BTreeMap<NodeId, usize>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Message {
    RequestVote {
        term: Term,
        last_log_idx: usize,
        last_log_term: Term,
    },
    VoteResponse {
        term: Term,
        granted: bool,
    },
    AppendEntries {
        term: Term,
        prev_idx: usize,
        prev_term: Term,
        leader_commit: usize,
        entries: Vec<LogEntry>,
    },
    AppendResponse {
        term: Term,
        success: bool,
        match_idx: usize,
        conflict_term: Term,
        conflict_idx: usize,
    },
}

impl Message {
    fn encode(&self) -> String {
        let mut out = String::new();
        match self {
            Self::RequestVote {
                term,
                last_log_idx,
                last_log_term,
            } => {
                let _ = write!(
                    out,
                    "RV:{}:{}:{}",
                    term.as_u64(),
                    last_log_idx,
                    last_log_term.as_u64()
                );
            }
            Self::VoteResponse { term, granted } => {
                let g = u8::from(*granted);
                let _ = write!(out, "VR:{}:{g}", term.as_u64());
            }
            Self::AppendEntries {
                term,
                prev_idx,
                prev_term,
                leader_commit,
                entries,
            } => {
                let _ = write!(
                    out,
                    "AE:{}:{}:{}:{}:",
                    term.as_u64(),
                    prev_idx,
                    prev_term.as_u64(),
                    leader_commit
                );
                encode_entries(entries, &mut out);
            }
            Self::AppendResponse {
                term,
                success,
                match_idx,
                conflict_term,
                conflict_idx,
            } => {
                let s = u8::from(*success);
                let _ = write!(
                    out,
                    "AR:{}:{s}:{}:{}:{}",
                    term.as_u64(),
                    match_idx,
                    conflict_term.as_u64(),
                    conflict_idx
                );
            }
        }
        out
    }

    fn decode(payload: &str) -> Option<Self> {
        let mut parts = payload.split(':');
        let tag = parts.next()?;
        match tag {
            "RV" => {
                let term = Term::parse(parts.next()?)?;
                let last_log_idx = parts.next()?.parse::<usize>().ok()?;
                let last_log_term = Term::parse(parts.next()?)?;
                Some(Self::RequestVote {
                    term,
                    last_log_idx,
                    last_log_term,
                })
            }
            "VR" => {
                let term = Term::parse(parts.next()?)?;
                let granted = match parts.next()? {
                    "1" => true,
                    "0" => false,
                    _ => return None,
                };
                Some(Self::VoteResponse { term, granted })
            }
            "AE" => {
                let term = Term::parse(parts.next()?)?;
                let prev_idx = parts.next()?.parse::<usize>().ok()?;
                let prev_term = Term::parse(parts.next()?)?;
                let leader_commit = parts.next()?.parse::<usize>().ok()?;
                let entries_str = parts.next()?;
                let entries = decode_entries(entries_str)?;
                Some(Self::AppendEntries {
                    term,
                    prev_idx,
                    prev_term,
                    leader_commit,
                    entries,
                })
            }
            "AR" => {
                let term = Term::parse(parts.next()?)?;
                let success = match parts.next()? {
                    "1" => true,
                    "0" => false,
                    _ => return None,
                };
                let match_idx = parts.next()?.parse::<usize>().ok()?;
                let conflict_term = Term::parse(parts.next()?)?;
                let conflict_idx = parts.next()?.parse::<usize>().ok()?;
                Some(Self::AppendResponse {
                    term,
                    success,
                    match_idx,
                    conflict_term,
                    conflict_idx,
                })
            }
            _ => None,
        }
    }
}

fn encode_entries(entries: &[LogEntry], out: &mut String) {
    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}/{}", entry.term.as_u64(), entry.value);
    }
}

fn decode_entries(raw: &str) -> Option<Vec<LogEntry>> {
    if raw.is_empty() {
        return Some(Vec::new());
    }
    let mut entries = Vec::new();
    for item in raw.split(',') {
        let (term_str, value) = item.split_once('/')?;
        let term = Term::parse(term_str)?;
        entries.push(LogEntry {
            term,
            value: value.to_owned(),
        });
    }
    Some(entries)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request<'a> {
    Start { me: NodeId, n: u8, blob: &'a str },
    Timeout,
    Beat,
    Recv { from: NodeId, payload: &'a str },
    Propose { value: &'a str },
}

impl<'a> Request<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let mut parts = line.split(' ');
        let kind = parts.next()?;
        match kind {
            "start" => {
                let me = NodeId::parse(parts.next()?)?;
                let n = parts.next()?.parse::<u8>().ok()?;
                let blob = parts.next()?;
                Some(Self::Start { me, n, blob })
            }
            "timeout" => Some(Self::Timeout),
            "beat" => Some(Self::Beat),
            "recv" => {
                let from = NodeId::parse(parts.next()?)?;
                let payload = parts.next()?;
                Some(Self::Recv { from, payload })
            }
            "propose" => {
                let value = parts.next()?;
                Some(Self::Propose { value })
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Send(NodeId, Message),
    Persist(String),
    Commit(String),
    Accept,
    Refuse,
}

impl Action {
    fn encode(&self) -> String {
        match self {
            Self::Send(to, msg) => format!("send {} {}", to.as_u8(), msg.encode()),
            Self::Persist(blob) => format!("persist {blob}"),
            Self::Commit(val) => format!("commit {val}"),
            Self::Accept => "accept".to_owned(),
            Self::Refuse => "refuse".to_owned(),
        }
    }
}

fn format_actions(actions: &[Action]) -> String {
    if actions.is_empty() {
        return "-".to_owned();
    }
    let mut out = String::new();
    for (idx, action) in actions.iter().enumerate() {
        if idx > 0 {
            out.push(';');
        }
        out.push_str(&action.encode());
    }
    out
}

const MAX_BATCH_ENTRIES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Node {
    me: NodeId,
    n: u8,
    current_term: Term,
    voted_for: Option<NodeId>,
    log: Vec<LogEntry>,
    role: Role,
    commit_index: usize,
    last_applied: usize,
}

impl Node {
    fn start(me: NodeId, n: u8, blob: &str) -> Self {
        let (current_term, voted_for, log) =
            decode_blob(blob).unwrap_or((Term::zero(), None, Vec::new()));
        Self {
            me,
            n,
            current_term,
            voted_for,
            log,
            role: Role::Follower,
            commit_index: 0,
            last_applied: 0,
        }
    }

    fn quorum(&self) -> usize {
        usize::from(self.n) / 2 + 1
    }

    fn peers(&self) -> Vec<NodeId> {
        (1..=self.n)
            .map(NodeId)
            .filter(|&id| id != self.me)
            .collect()
    }

    fn last_log_idx(&self) -> usize {
        self.log.len()
    }

    fn term_at(&self, idx: usize) -> Term {
        if idx == 0 {
            Term::zero()
        } else {
            self.log
                .get(idx - 1)
                .map_or_else(Term::zero, |entry| entry.term)
        }
    }

    fn last_log_term(&self) -> Term {
        self.term_at(self.last_log_idx())
    }

    fn encode_blob(&self) -> String {
        let mut out = String::new();
        let voted = self.voted_for.map_or(0, NodeId::as_u8);
        let _ = write!(out, "{}:{voted}:", self.current_term.as_u64());
        encode_entries(&self.log, &mut out);
        out
    }

    fn emit_commits(&mut self, actions: &mut Vec<Action>) {
        while self.last_applied < self.commit_index {
            self.last_applied += 1;
            if let Some(entry) = self.log.get(self.last_applied - 1) {
                actions.push(Action::Commit(entry.value.clone()));
            }
        }
    }

    fn build_append_entries(&self, next_idx: usize) -> Message {
        let clamped_next = next_idx.clamp(1, self.log.len() + 1);
        let prev_idx = clamped_next - 1;
        let prev_term = self.term_at(prev_idx);
        let entries = self
            .log
            .get(prev_idx..)
            .map_or_default(|slice| slice.iter().take(MAX_BATCH_ENTRIES).cloned().collect());
        Message::AppendEntries {
            term: self.current_term,
            prev_idx,
            prev_term,
            leader_commit: self.commit_index,
            entries,
        }
    }

    fn send_append_entries_to_all(&self, actions: &mut Vec<Action>) {
        if let Role::Leader { next_index, .. } = &self.role {
            for peer in self.peers() {
                let next_idx = next_index.get(&peer).copied().unwrap_or(self.log.len() + 1);
                actions.push(Action::Send(peer, self.build_append_entries(next_idx)));
            }
        }
    }

    fn handle_timeout(&mut self, actions: &mut Vec<Action>) {
        self.current_term = self.current_term.next();
        self.voted_for = Some(self.me);
        let mut votes = BTreeSet::new();
        votes.insert(self.me);
        self.role = Role::Candidate { votes };
        actions.push(Action::Persist(self.encode_blob()));
        let rv = Message::RequestVote {
            term: self.current_term,
            last_log_idx: self.last_log_idx(),
            last_log_term: self.last_log_term(),
        };
        for peer in self.peers() {
            actions.push(Action::Send(peer, rv.clone()));
        }
    }

    fn handle_beat(&self, actions: &mut Vec<Action>) {
        match &self.role {
            Role::Follower => {}
            Role::Candidate { votes } => {
                let rv = Message::RequestVote {
                    term: self.current_term,
                    last_log_idx: self.last_log_idx(),
                    last_log_term: self.last_log_term(),
                };
                for peer in self.peers() {
                    if !votes.contains(&peer) {
                        actions.push(Action::Send(peer, rv.clone()));
                    }
                }
            }
            Role::Leader { .. } => {
                self.send_append_entries_to_all(actions);
            }
        }
    }

    fn handle_propose(&mut self, value: &str, actions: &mut Vec<Action>) {
        if matches!(self.role, Role::Leader { .. }) {
            self.log.push(LogEntry {
                term: self.current_term,
                value: value.to_owned(),
            });
            actions.push(Action::Accept);
            actions.push(Action::Persist(self.encode_blob()));
            self.send_append_entries_to_all(actions);
        } else {
            actions.push(Action::Refuse);
        }
    }

    fn handle_recv(&mut self, from: NodeId, msg: Message, actions: &mut Vec<Action>) {
        let msg_term = match &msg {
            Message::RequestVote { term, .. }
            | Message::VoteResponse { term, .. }
            | Message::AppendEntries { term, .. }
            | Message::AppendResponse { term, .. } => *term,
        };

        let mut dirty = false;
        if msg_term > self.current_term {
            self.current_term = msg_term;
            self.voted_for = None;
            self.role = Role::Follower;
            dirty = true;
        }

        match msg {
            Message::RequestVote {
                term,
                last_log_idx,
                last_log_term,
            } => {
                let mut granted = false;
                if term == self.current_term {
                    let can_vote = self.voted_for.is_none() || self.voted_for == Some(from);
                    let my_last_term = self.last_log_term();
                    let my_last_idx = self.last_log_idx();
                    let log_ok = last_log_term > my_last_term
                        || (last_log_term == my_last_term && last_log_idx >= my_last_idx);
                    if can_vote && log_ok {
                        self.voted_for = Some(from);
                        dirty = true;
                        granted = true;
                    }
                }
                if dirty {
                    actions.push(Action::Persist(self.encode_blob()));
                }
                actions.push(Action::Send(
                    from,
                    Message::VoteResponse {
                        term: self.current_term,
                        granted,
                    },
                ));
            }
            Message::VoteResponse { term, granted } => {
                if dirty {
                    actions.push(Action::Persist(self.encode_blob()));
                }
                if term != self.current_term || !granted {
                    return;
                }
                let became_leader = if let Role::Candidate { votes } = &mut self.role {
                    votes.insert(from);
                    votes.len() >= self.quorum()
                } else {
                    false
                };
                if became_leader {
                    let mut next_index = BTreeMap::new();
                    let mut match_index = BTreeMap::new();
                    for peer in self.peers() {
                        next_index.insert(peer, self.log.len() + 1);
                        match_index.insert(peer, 0);
                    }
                    self.role = Role::Leader {
                        next_index,
                        match_index,
                    };
                    self.send_append_entries_to_all(actions);
                }
            }
            Message::AppendEntries {
                term,
                prev_idx,
                prev_term,
                leader_commit,
                entries,
            } => {
                if term < self.current_term {
                    if dirty {
                        actions.push(Action::Persist(self.encode_blob()));
                    }
                    actions.push(Action::Send(
                        from,
                        Message::AppendResponse {
                            term: self.current_term,
                            success: false,
                            match_idx: 0,
                            conflict_term: Term::zero(),
                            conflict_idx: 0,
                        },
                    ));
                    return;
                }

                if matches!(self.role, Role::Candidate { .. }) {
                    self.role = Role::Follower;
                }

                if prev_idx > self.log.len() {
                    if dirty {
                        actions.push(Action::Persist(self.encode_blob()));
                    }
                    actions.push(Action::Send(
                        from,
                        Message::AppendResponse {
                            term: self.current_term,
                            success: false,
                            match_idx: 0,
                            conflict_term: Term::zero(),
                            conflict_idx: self.log.len() + 1,
                        },
                    ));
                    return;
                }

                if prev_idx > 0 && self.term_at(prev_idx) != prev_term {
                    let conflict_term = self.term_at(prev_idx);
                    let mut conflict_idx = prev_idx;
                    while conflict_idx > 1 && self.term_at(conflict_idx - 1) == conflict_term {
                        conflict_idx -= 1;
                    }
                    if dirty {
                        actions.push(Action::Persist(self.encode_blob()));
                    }
                    actions.push(Action::Send(
                        from,
                        Message::AppendResponse {
                            term: self.current_term,
                            success: false,
                            match_idx: 0,
                            conflict_term,
                            conflict_idx,
                        },
                    ));
                    return;
                }

                for (offset, entry) in entries.iter().enumerate() {
                    let idx = prev_idx + 1 + offset;
                    if idx <= self.log.len() {
                        if self.term_at(idx) != entry.term {
                            self.log.truncate(idx - 1);
                            self.log.push(entry.clone());
                            dirty = true;
                        }
                    } else {
                        self.log.push(entry.clone());
                        dirty = true;
                    }
                }

                let last_new_idx = prev_idx + entries.len();
                let new_commit = leader_commit.min(last_new_idx);
                if new_commit > self.commit_index {
                    self.commit_index = new_commit;
                }

                if dirty {
                    actions.push(Action::Persist(self.encode_blob()));
                }
                self.emit_commits(actions);
                actions.push(Action::Send(
                    from,
                    Message::AppendResponse {
                        term: self.current_term,
                        success: true,
                        match_idx: last_new_idx,
                        conflict_term: Term::zero(),
                        conflict_idx: 0,
                    },
                ));
            }
            Message::AppendResponse {
                term,
                success,
                match_idx,
                conflict_term,
                conflict_idx,
            } => {
                if dirty {
                    actions.push(Action::Persist(self.encode_blob()));
                }
                if term != self.current_term {
                    return;
                }
                let quorum = self.quorum();
                let log_len = self.log.len();

                if success {
                    let mut new_commit = self.commit_index;
                    if let Role::Leader {
                        next_index,
                        match_index,
                    } = &mut self.role
                    {
                        let m = match_index.entry(from).or_insert(0);
                        if match_idx > *m {
                            *m = match_idx;
                        }
                        let n_idx = next_index.entry(from).or_insert(log_len + 1);
                        if match_idx + 1 > *n_idx {
                            *n_idx = match_idx + 1;
                        }

                        for idx in (self.commit_index + 1..=log_len).rev() {
                            if self
                                .log
                                .get(idx - 1)
                                .is_some_and(|e| e.term == self.current_term)
                            {
                                let count = 1 + match_index.values().filter(|&&v| v >= idx).count();
                                if count >= quorum {
                                    new_commit = idx;
                                    break;
                                }
                            }
                        }
                    }
                    if new_commit > self.commit_index {
                        self.commit_index = new_commit;
                        self.emit_commits(actions);
                        self.send_append_entries_to_all(actions);
                    }
                } else {
                    let mut resend_next = None;
                    if let Role::Leader {
                        next_index,
                        match_index,
                    } = &mut self.role
                    {
                        let matched = match_index.get(&from).copied().unwrap_or(0);
                        let candidate_next = if conflict_term == Term::zero() {
                            conflict_idx
                        } else if let Some(last_pos) =
                            self.log.iter().rposition(|e| e.term == conflict_term)
                        {
                            last_pos + 2
                        } else {
                            conflict_idx
                        };
                        let updated = candidate_next.max(matched + 1).min(log_len + 1);
                        next_index.insert(from, updated);
                        resend_next = Some(updated);
                    }
                    if let Some(next_idx) = resend_next {
                        actions.push(Action::Send(from, self.build_append_entries(next_idx)));
                    }
                }
            }
        }
    }
}

fn decode_blob(blob: &str) -> Option<(Term, Option<NodeId>, Vec<LogEntry>)> {
    if blob == "-" {
        return Some((Term::zero(), None, Vec::new()));
    }
    let mut parts = blob.split(':');
    let term = Term::parse(parts.next()?)?;
    let voted_raw = parts.next()?.parse::<u8>().ok()?;
    let voted_for = if voted_raw == 0 {
        None
    } else {
        Some(NodeId(voted_raw))
    };
    let entries_str = parts.next()?;
    let log = decode_entries(entries_str)?;
    Some((term, voted_for, log))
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
        let Some(req) = Request::parse(line) else {
            return "-".to_owned();
        };
        let mut actions = Vec::new();
        match req {
            Request::Start { me, n, blob } => {
                self.node = Some(Node::start(me, n, blob));
            }
            Request::Timeout => {
                if let Some(node) = &mut self.node {
                    node.handle_timeout(&mut actions);
                }
            }
            Request::Beat => {
                if let Some(node) = &self.node {
                    node.handle_beat(&mut actions);
                }
            }
            Request::Recv { from, payload } => {
                if let (Some(node), Some(msg)) = (&mut self.node, Message::decode(payload)) {
                    node.handle_recv(from, msg, &mut actions);
                }
            }
            Request::Propose { value } => {
                if let Some(node) = &mut self.node {
                    node.handle_propose(value, &mut actions);
                } else {
                    actions.push(Action::Refuse);
                }
            }
        }
        format_actions(&actions)
    }
}

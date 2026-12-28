use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    term: u64,
    value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Role {
    #[default]
    Follower,
    Candidate {
        votes: Vec<u8>,
    },
    Leader {
        next_index: Vec<usize>,
        match_index: Vec<usize>,
    },
}

enum Request {
    Start { me: u8, n: u8, blob: String },
    Timeout,
    Beat,
    Recv { from: u8, msg: Message },
    Propose { value: String },
}

enum Message {
    RequestVote {
        term: u64,
        candidate_id: u8,
        last_log_index: usize,
        last_log_term: u64,
    },
    RequestVoteResp {
        term: u64,
        vote_granted: bool,
    },
    AppendEntries {
        term: u64,
        prev_log_index: usize,
        prev_log_term: u64,
        leader_commit: usize,
        entries: Vec<LogEntry>,
    },
    AppendEntriesResp {
        term: u64,
        success: bool,
        match_index: usize,
    },
}

enum Action {
    Send { to: u8, msg: Message },
    Persist(String),
    Commit(String),
    Accept,
    Refuse,
}

impl Action {
    fn encode(&self) -> String {
        match self {
            Self::Send { to, msg } => format!("send {to} {}", msg.encode()),
            Self::Persist(blob) => format!("persist {blob}"),
            Self::Commit(value) => format!("commit {value}"),
            Self::Accept => "accept".to_owned(),
            Self::Refuse => "refuse".to_owned(),
        }
    }
}

impl Message {
    fn encode(&self) -> String {
        match self {
            Self::RequestVote {
                term,
                candidate_id,
                last_log_index,
                last_log_term,
            } => format!("RV:{term}:{candidate_id}:{last_log_index}:{last_log_term}"),
            Self::RequestVoteResp { term, vote_granted } => {
                let g = u8::from(*vote_granted);
                format!("RVR:{term}:{g}")
            }
            Self::AppendEntries {
                term,
                prev_log_index,
                prev_log_term,
                leader_commit,
                entries,
            } => {
                let mut out =
                    format!("AE:{term}:{prev_log_index}:{prev_log_term}:{leader_commit}:");
                encode_entries(entries, &mut out);
                out
            }
            Self::AppendEntriesResp {
                term,
                success,
                match_index,
            } => {
                let s = u8::from(*success);
                format!("AER:{term}:{s}:{match_index}")
            }
        }
    }

    fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split(':');
        let tag = parts.next()?;
        match tag {
            "RV" => {
                let term = parts.next()?.parse().ok()?;
                let candidate_id = parts.next()?.parse().ok()?;
                let last_log_index = parts.next()?.parse().ok()?;
                let last_log_term = parts.next()?.parse().ok()?;
                Some(Self::RequestVote {
                    term,
                    candidate_id,
                    last_log_index,
                    last_log_term,
                })
            }
            "RVR" => {
                let term = parts.next()?.parse().ok()?;
                let vote_granted = match parts.next()? {
                    "1" => true,
                    "0" => false,
                    _ => return None,
                };
                Some(Self::RequestVoteResp { term, vote_granted })
            }
            "AE" => {
                let term = parts.next()?.parse().ok()?;
                let prev_log_index = parts.next()?.parse().ok()?;
                let prev_log_term = parts.next()?.parse().ok()?;
                let leader_commit = parts.next()?.parse().ok()?;
                let entries_str = parts.next()?;
                let entries = parse_entries(entries_str)?;
                Some(Self::AppendEntries {
                    term,
                    prev_log_index,
                    prev_log_term,
                    leader_commit,
                    entries,
                })
            }
            "AER" => {
                let term = parts.next()?.parse().ok()?;
                let success = match parts.next()? {
                    "1" => true,
                    "0" => false,
                    _ => return None,
                };
                let match_index = parts.next()?.parse().ok()?;
                Some(Self::AppendEntriesResp {
                    term,
                    success,
                    match_index,
                })
            }
            _ => None,
        }
    }
}

fn encode_entries(entries: &[LogEntry], out: &mut String) {
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}.{}", entry.term, entry.value);
    }
}

fn parse_entries(s: &str) -> Option<Vec<LogEntry>> {
    if s.is_empty() {
        return Some(Vec::new());
    }
    let mut entries = Vec::new();
    for item in s.split(',') {
        let mut kv = item.split('.');
        let term = kv.next()?.parse().ok()?;
        let value = kv.next()?.to_owned();
        entries.push(LogEntry { term, value });
    }
    Some(entries)
}

fn parse_request(line: &str) -> Option<Request> {
    let mut parts = line.split_whitespace();
    match parts.next()? {
        "start" => {
            let me = parts.next()?.parse().ok()?;
            let n = parts.next()?.parse().ok()?;
            let blob = parts.next()?.to_owned();
            Some(Request::Start { me, n, blob })
        }
        "timeout" => Some(Request::Timeout),
        "beat" => Some(Request::Beat),
        "recv" => {
            let from = parts.next()?.parse().ok()?;
            let payload = parts.next()?;
            let msg = Message::parse(payload)?;
            Some(Request::Recv { from, msg })
        }
        "propose" => {
            let value = parts.next()?.to_owned();
            Some(Request::Propose { value })
        }
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    me: u8,
    n: u8,
    current_term: u64,
    voted_for: Option<u8>,
    log: Vec<LogEntry>,
    commit_index: usize,
    last_applied: usize,
    role: Role,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str) -> String {
        let Some(req) = parse_request(line) else {
            return "-".to_owned();
        };
        let mut actions = Vec::new();
        match req {
            Request::Start { me, n, blob } => self.on_start(me, n, &blob),
            Request::Timeout => self.on_timeout(&mut actions),
            Request::Beat => self.on_beat(&mut actions),
            Request::Recv { from, msg } => self.on_recv(from, msg, &mut actions),
            Request::Propose { value } => self.on_propose(value, &mut actions),
        }
        if actions.is_empty() {
            "-".to_owned()
        } else {
            actions
                .iter()
                .map(Action::encode)
                .collect::<Vec<_>>()
                .join(";")
        }
    }

    fn majority(&self) -> usize {
        usize::from(self.n / 2 + 1)
    }

    fn last_log_index(&self) -> usize {
        self.log.len()
    }

    fn last_log_term(&self) -> u64 {
        self.log.last().map_or(0, |e| e.term)
    }

    fn term_at(&self, index: usize) -> Option<u64> {
        if index == 0 {
            Some(0)
        } else {
            self.log.get(index - 1).map(|e| e.term)
        }
    }

    fn encode_blob(&self) -> String {
        let voted = self.voted_for.unwrap_or(0);
        let mut out = format!("v1:{}:{}:", self.current_term, voted);
        encode_entries(&self.log, &mut out);
        out
    }

    fn decode_blob(&mut self, blob: &str) {
        if blob == "-" {
            return;
        }
        let mut parts = blob.split(':');
        if parts.next() != Some("v1") {
            return;
        }
        if let Some(t) = parts.next().and_then(|s| s.parse().ok()) {
            self.current_term = t;
        }
        if let Some(v) = parts.next().and_then(|s| s.parse::<u8>().ok()) {
            self.voted_for = if v == 0 { None } else { Some(v) };
        }
        if let Some(entries) = parts.next().and_then(parse_entries) {
            self.log = entries;
        }
    }

    fn on_start(&mut self, me: u8, n: u8, blob: &str) {
        *self = Self {
            me,
            n,
            current_term: 0,
            voted_for: None,
            log: Vec::new(),
            commit_index: 0,
            last_applied: 0,
            role: Role::Follower,
        };
        self.decode_blob(blob);
    }

    fn push_persist(&self, actions: &mut Vec<Action>) {
        actions.push(Action::Persist(self.encode_blob()));
    }

    fn push_commits(&mut self, actions: &mut Vec<Action>) {
        while self.last_applied < self.commit_index {
            if let Some(entry) = self.log.get(self.last_applied) {
                actions.push(Action::Commit(entry.value.clone()));
                self.last_applied += 1;
            } else {
                break;
            }
        }
    }

    fn on_timeout(&mut self, actions: &mut Vec<Action>) {
        self.current_term += 1;
        self.voted_for = Some(self.me);
        self.role = Role::Candidate {
            votes: vec![self.me],
        };
        self.push_persist(actions);
        self.send_request_votes(actions);
    }

    fn send_request_votes(&self, actions: &mut Vec<Action>) {
        let last_log_index = self.last_log_index();
        let last_log_term = self.last_log_term();
        for peer in 1..=self.n {
            if peer != self.me {
                actions.push(Action::Send {
                    to: peer,
                    msg: Message::RequestVote {
                        term: self.current_term,
                        candidate_id: self.me,
                        last_log_index,
                        last_log_term,
                    },
                });
            }
        }
    }

    fn send_append_entries_all(&self, next_index: &[usize], actions: &mut Vec<Action>) {
        for peer in 1..=self.n {
            if peer == self.me {
                continue;
            }
            let next_idx = next_index
                .get(usize::from(peer - 1))
                .copied()
                .unwrap_or(self.log.len() + 1)
                .max(1);
            let prev_log_index = next_idx - 1;
            let prev_log_term = self.term_at(prev_log_index).unwrap_or(0);
            let entries = self.log.get(prev_log_index..).unwrap_or(&[]).to_vec();
            actions.push(Action::Send {
                to: peer,
                msg: Message::AppendEntries {
                    term: self.current_term,
                    prev_log_index,
                    prev_log_term,
                    leader_commit: self.commit_index,
                    entries,
                },
            });
        }
    }

    fn on_beat(&mut self, actions: &mut Vec<Action>) {
        match &self.role {
            Role::Follower => {}
            Role::Candidate { .. } => self.send_request_votes(actions),
            Role::Leader { next_index, .. } => {
                self.send_append_entries_all(next_index, actions);
            }
        }
    }

    fn on_propose(&mut self, value: String, actions: &mut Vec<Action>) {
        let next_index = match &self.role {
            Role::Leader { next_index, .. } => next_index.clone(),
            Role::Follower | Role::Candidate { .. } => {
                actions.push(Action::Refuse);
                return;
            }
        };
        actions.push(Action::Accept);
        self.log.push(LogEntry {
            term: self.current_term,
            value,
        });
        self.push_persist(actions);
        self.send_append_entries_all(&next_index, actions);
    }

    fn on_recv(&mut self, from: u8, msg: Message, actions: &mut Vec<Action>) {
        match msg {
            Message::RequestVote {
                term,
                candidate_id,
                last_log_index,
                last_log_term,
            } => self.on_request_vote(
                from,
                term,
                candidate_id,
                last_log_index,
                last_log_term,
                actions,
            ),
            Message::RequestVoteResp { term, vote_granted } => {
                self.on_request_vote_resp(from, term, vote_granted, actions);
            }
            Message::AppendEntries {
                term,
                prev_log_index,
                prev_log_term,
                leader_commit,
                entries,
            } => self.on_append_entries(
                from,
                term,
                prev_log_index,
                prev_log_term,
                leader_commit,
                entries,
                actions,
            ),
            Message::AppendEntriesResp {
                term,
                success,
                match_index,
            } => self.on_append_entries_resp(from, term, success, match_index, actions),
        }
    }

    fn on_request_vote(
        &mut self,
        from: u8,
        term: u64,
        candidate_id: u8,
        last_log_index: usize,
        last_log_term: u64,
        actions: &mut Vec<Action>,
    ) {
        let mut dirty = false;
        if term > self.current_term {
            self.current_term = term;
            self.voted_for = None;
            self.role = Role::Follower;
            dirty = true;
        }
        let up_to_date =
            (last_log_term, last_log_index) >= (self.last_log_term(), self.last_log_index());
        let can_vote = term == self.current_term
            && (self.voted_for.is_none() || self.voted_for == Some(candidate_id))
            && up_to_date;
        if can_vote {
            self.voted_for = Some(candidate_id);
            dirty = true;
        }
        if dirty {
            self.push_persist(actions);
        }
        actions.push(Action::Send {
            to: from,
            msg: Message::RequestVoteResp {
                term: self.current_term,
                vote_granted: can_vote,
            },
        });
    }

    fn on_request_vote_resp(
        &mut self,
        from: u8,
        term: u64,
        vote_granted: bool,
        actions: &mut Vec<Action>,
    ) {
        if term > self.current_term {
            self.current_term = term;
            self.voted_for = None;
            self.role = Role::Follower;
            self.push_persist(actions);
            return;
        }
        if term != self.current_term || !vote_granted {
            return;
        }
        let become_leader = match &mut self.role {
            Role::Candidate { votes } => {
                if !votes.contains(&from) {
                    votes.push(from);
                }
                votes.len() >= self.majority()
            }
            Role::Follower | Role::Leader { .. } => false,
        };
        if become_leader {
            let n = usize::from(self.n);
            let next_index = vec![self.log.len() + 1; n];
            let match_index = vec![0; n];
            self.send_append_entries_all(&next_index, actions);
            self.role = Role::Leader {
                next_index,
                match_index,
            };
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_append_entries(
        &mut self,
        from: u8,
        term: u64,
        prev_log_index: usize,
        prev_log_term: u64,
        leader_commit: usize,
        entries: Vec<LogEntry>,
        actions: &mut Vec<Action>,
    ) {
        if term < self.current_term {
            actions.push(Action::Send {
                to: from,
                msg: Message::AppendEntriesResp {
                    term: self.current_term,
                    success: false,
                    match_index: 0,
                },
            });
            return;
        }
        let mut dirty = false;
        if term > self.current_term {
            self.current_term = term;
            self.voted_for = None;
            dirty = true;
        }
        self.role = Role::Follower;
        if self.term_at(prev_log_index) != Some(prev_log_term) {
            if dirty {
                self.push_persist(actions);
            }
            actions.push(Action::Send {
                to: from,
                msg: Message::AppendEntriesResp {
                    term: self.current_term,
                    success: false,
                    match_index: 0,
                },
            });
            return;
        }
        let last_new_index = prev_log_index + entries.len();
        for (offset, entry) in entries.into_iter().enumerate() {
            let idx = prev_log_index + offset;
            match self.log.get(idx) {
                Some(existing) if existing.term == entry.term => {}
                Some(_) => {
                    self.log.truncate(idx);
                    self.log.push(entry);
                    dirty = true;
                }
                None => {
                    self.log.push(entry);
                    dirty = true;
                }
            }
        }
        if leader_commit > self.commit_index {
            self.commit_index = leader_commit.min(last_new_index);
        }
        if dirty {
            self.push_persist(actions);
        }
        self.push_commits(actions);
        actions.push(Action::Send {
            to: from,
            msg: Message::AppendEntriesResp {
                term: self.current_term,
                success: true,
                match_index: last_new_index,
            },
        });
    }

    fn on_append_entries_resp(
        &mut self,
        from: u8,
        term: u64,
        success: bool,
        match_index: usize,
        actions: &mut Vec<Action>,
    ) {
        if term > self.current_term {
            self.current_term = term;
            self.voted_for = None;
            self.role = Role::Follower;
            self.push_persist(actions);
            return;
        }
        if term != self.current_term || from == 0 || from > self.n {
            return;
        }
        let peer_idx = usize::from(from - 1);
        let me = self.me;
        let majority = self.majority();
        let current_term = self.current_term;
        let n_nodes = self.n;
        let mut new_commit = self.commit_index;
        match &mut self.role {
            Role::Leader {
                next_index,
                match_index: matches,
            } => {
                if success {
                    if let Some(m) = matches.get_mut(peer_idx) {
                        *m = (*m).max(match_index);
                    }
                    if let Some(nx) = next_index.get_mut(peer_idx) {
                        *nx = (*nx).max(match_index + 1);
                    }
                    for idx in (self.commit_index + 1)..=self.log.len() {
                        if self.log.get(idx - 1).map(|e| e.term) != Some(current_term) {
                            continue;
                        }
                        let mut count = 0_usize;
                        for node in 1..=n_nodes {
                            if node == me
                                || matches
                                    .get(usize::from(node - 1))
                                    .is_some_and(|&m| m >= idx)
                            {
                                count += 1;
                            }
                        }
                        if count >= majority {
                            new_commit = idx;
                        }
                    }
                } else if let Some(nx) = next_index.get_mut(peer_idx) {
                    *nx = nx.saturating_sub(1).max(1);
                }
            }
            Role::Follower | Role::Candidate { .. } => {}
        }
        if new_commit > self.commit_index {
            self.commit_index = new_commit;
            self.push_commits(actions);
        }
    }
}

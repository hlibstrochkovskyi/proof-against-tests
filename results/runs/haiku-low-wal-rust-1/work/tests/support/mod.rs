use solution::disk::{Disk, Fault, File};
use std::collections::BTreeMap;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        let bound = u64::try_from(bound).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % bound).unwrap_or(0)
    }
}

#[derive(Clone, Debug)]
struct Node {
    current: Vec<u8>,
    versions: Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug)]
enum DirOp {
    Link(&'static str, usize),
    Rename(&'static str, &'static str),
}

type Names = BTreeMap<&'static str, usize>;

fn apply_dir(names: &mut Names, op: DirOp) {
    match op {
        DirOp::Link(name, id) => {
            names.insert(name, id);
        }
        DirOp::Rename(from, to) => {
            if let Some(id) = names.remove(from) {
                names.insert(to, id);
            }
        }
    }
}

fn resolve(node: &Node, rng: &mut Rng) -> Vec<u8> {
    let min = node.versions.iter().map(Vec::len).min().unwrap_or(0);
    let max = node.versions.iter().map(Vec::len).max().unwrap_or(0);
    let len = min + rng.below(max - min + 1);
    let mut out = Vec::with_capacity(max + 4);
    for block in 0..max.div_ceil(4) {
        let choice = rng.below(node.versions.len());
        let version: &[u8] = match node.versions.get(choice) {
            Some(version) => version,
            None => &[],
        };
        for offset in 0..4 {
            out.push(version.get(block * 4 + offset).copied().unwrap_or(0));
        }
    }
    out.truncate(len);
    out
}

pub struct Sim {
    nodes: Vec<Node>,
    visible: Names,
    durable: Names,
    pending: Vec<DirOp>,
    pub ops: usize,
    pub crash_at: Option<(usize, bool)>,
    pub sabotage_sync: bool,
    pub written: usize,
    rng: Rng,
}

impl Sim {
    pub fn new(seed: u64) -> Self {
        Self {
            nodes: Vec::new(),
            visible: Names::new(),
            durable: Names::new(),
            pending: Vec::new(),
            ops: 0,
            crash_at: None,
            sabotage_sync: false,
            written: 0,
            rng: Rng::new(seed),
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.visible
            .values()
            .filter_map(|&id| self.nodes.get(id))
            .map(|node| node.current.len())
            .sum()
    }

    fn next_crash(&mut self) -> Option<bool> {
        let index = self.ops;
        self.ops += 1;
        match self.crash_at {
            Some((at, before)) if at == index => {
                self.crash_at = None;
                Some(before)
            }
            _ => None,
        }
    }

    fn run_op(
        &mut self,
        perform: impl FnOnce(&mut Self) -> Result<(), Fault>,
    ) -> Result<(), Fault> {
        match self.next_crash() {
            Some(true) => Err(Fault::PowerLoss),
            Some(false) => {
                perform(self)?;
                Err(Fault::PowerLoss)
            }
            None => perform(self),
        }
    }

    fn ensure(&mut self, name: &'static str) -> usize {
        if let Some(&id) = self.visible.get(name) {
            return id;
        }
        self.nodes.push(Node {
            current: Vec::new(),
            versions: vec![Vec::new()],
        });
        let id = self.nodes.len() - 1;
        self.visible.insert(name, id);
        self.pending.push(DirOp::Link(name, id));
        id
    }

    fn with_node(
        &mut self,
        name: &'static str,
        edit: impl FnOnce(&mut Vec<u8>),
    ) -> Result<(), Fault> {
        let id = self.ensure(name);
        let node = self.nodes.get_mut(id).ok_or(Fault::Protocol)?;
        edit(&mut node.current);
        let snapshot = node.current.clone();
        node.versions.push(snapshot);
        Ok(())
    }

    fn apply_write(&mut self, name: &'static str, offset: usize, data: &[u8]) -> Result<(), Fault> {
        self.written += data.len();
        let end = offset + data.len();
        self.with_node(name, |content| {
            if content.len() < end {
                content.resize(end, 0);
            }
            content
                .iter_mut()
                .skip(offset)
                .zip(data)
                .for_each(|(slot, byte)| *slot = *byte);
        })
    }

    fn apply_trunc(&mut self, name: &'static str, len: usize) -> Result<(), Fault> {
        self.with_node(name, |content| content.resize(len, 0))
    }

    fn apply_sync(&mut self, name: &'static str) -> Result<(), Fault> {
        let id = *self.visible.get(name).ok_or(Fault::Protocol)?;
        if self.sabotage_sync {
            return Ok(());
        }
        let node = self.nodes.get_mut(id).ok_or(Fault::Protocol)?;
        let snapshot = node.current.clone();
        node.versions = vec![snapshot];
        Ok(())
    }

    fn apply_rename(&mut self, from: &'static str, to: &'static str) -> Result<(), Fault> {
        let id = self.visible.remove(from).ok_or(Fault::Protocol)?;
        self.visible.insert(to, id);
        self.pending.push(DirOp::Rename(from, to));
        Ok(())
    }

    pub fn power_loss(&mut self) {
        let keep = self.rng.below(self.pending.len() + 1);
        let mut names = self.durable.clone();
        for &op in self.pending.iter().take(keep) {
            apply_dir(&mut names, op);
        }
        for node in &mut self.nodes {
            let content = resolve(node, &mut self.rng);
            node.versions = vec![content.clone()];
            node.current = content;
        }
        self.visible = names.clone();
        self.durable = names;
        self.pending.clear();
    }
}

impl Disk for Sim {
    fn read(&mut self, file: File) -> Result<Option<Vec<u8>>, Fault> {
        if self.next_crash().is_some() {
            return Err(Fault::PowerLoss);
        }
        Ok(self
            .visible
            .get(file.name())
            .and_then(|&id| self.nodes.get(id))
            .map(|node| node.current.clone()))
    }

    fn write(&mut self, file: File, offset: usize, data: &[u8]) -> Result<(), Fault> {
        self.run_op(|sim| sim.apply_write(file.name(), offset, data))
    }

    fn trunc(&mut self, file: File, len: usize) -> Result<(), Fault> {
        self.run_op(|sim| sim.apply_trunc(file.name(), len))
    }

    fn sync(&mut self, file: File) -> Result<(), Fault> {
        self.run_op(|sim| sim.apply_sync(file.name()))
    }

    fn rename(&mut self, from: File, to: File) -> Result<(), Fault> {
        self.run_op(|sim| sim.apply_rename(from.name(), to.name()))
    }

    fn syncdir(&mut self) -> Result<(), Fault> {
        self.run_op(|sim| {
            sim.durable = sim.visible.clone();
            sim.pending.clear();
            Ok(())
        })
    }
}

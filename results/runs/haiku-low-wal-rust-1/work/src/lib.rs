pub mod disk;
mod model;
mod record;
mod request;

use std::collections::BTreeMap;

use disk::{Disk, Fault, File};
use model::{Entry, Key, Value};
use request::Request;

const LOG_LIMIT: usize = 3000;
const ERROR: &str = "reply error";

#[derive(Debug, Default)]
pub struct Machine {
    store: Option<Store>,
}

#[derive(Debug)]
struct Store {
    generation: u8,
    state: BTreeMap<Key, Value>,
    log_len: usize,
}

impl Machine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(&mut self, line: &str, disk: &mut impl Disk) -> Result<String, Fault> {
        let Some(request) = Request::parse(line) else {
            return Ok(ERROR.to_owned());
        };
        match request {
            Request::Open => {
                self.store = Some(recover(disk)?);
                Ok("reply ready".to_owned())
            }
            Request::Get(key) => {
                let Some(store) = self.store.as_ref() else {
                    return Ok(ERROR.to_owned());
                };
                Ok(match store.state.get(&key) {
                    Some(value) => format!("reply val {}", value.as_str()),
                    None => "reply none".to_owned(),
                })
            }
            Request::Change(entries) => {
                let Some(store) = self.store.as_mut() else {
                    return Ok(ERROR.to_owned());
                };
                commit(store, disk, &entries)?;
                Ok("reply ok".to_owned())
            }
        }
    }
}

fn apply(state: &mut BTreeMap<Key, Value>, entries: &[Entry]) {
    for (key, value) in entries {
        match value {
            Some(value) => {
                state.insert(key.clone(), value.clone());
            }
            None => {
                state.remove(key);
            }
        }
    }
}

fn recover(disk: &mut impl Disk) -> Result<Store, Fault> {
    let mut state = BTreeMap::new();
    let mut generation = 0;
    if let Some(bytes) = disk.read(File::Snap)?
        && let Some((image, _)) = record::decode(&bytes)
    {
        generation = image.generation;
        apply(&mut state, &image.entries);
    }
    let log = disk.read(File::Log)?.unwrap_or_default();
    let (batches, valid_len) = record::read_log(&log, generation);
    for batch in &batches {
        apply(&mut state, batch);
    }
    disk.syncdir()?;
    disk.trunc(File::Log, valid_len)?;
    disk.sync(File::Log)?;
    disk.syncdir()?;
    Ok(Store {
        generation,
        state,
        log_len: valid_len,
    })
}

fn commit(store: &mut Store, disk: &mut impl Disk, entries: &[Entry]) -> Result<(), Fault> {
    let mut image = record::encode(store.generation, entries);
    if store.log_len + image.len() > LOG_LIMIT {
        checkpoint(store, disk)?;
        image = record::encode(store.generation, entries);
    }
    disk.write(File::Log, store.log_len, &image)?;
    disk.sync(File::Log)?;
    store.log_len += image.len();
    apply(&mut store.state, entries);
    Ok(())
}

fn checkpoint(store: &mut Store, disk: &mut impl Disk) -> Result<(), Fault> {
    let generation = store.generation.wrapping_add(1);
    let entries: Vec<Entry> = store
        .state
        .iter()
        .map(|(key, value)| (key.clone(), Some(value.clone())))
        .collect();
    let image = record::encode(generation, &entries);
    disk.write(File::Tmp, 0, &image)?;
    disk.trunc(File::Tmp, image.len())?;
    disk.sync(File::Tmp)?;
    disk.rename(File::Tmp, File::Snap)?;
    disk.syncdir()?;
    disk.trunc(File::Log, 0)?;
    disk.sync(File::Log)?;
    store.generation = generation;
    store.log_len = 0;
    Ok(())
}

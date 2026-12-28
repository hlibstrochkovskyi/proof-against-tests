use crate::model::{Entry, Key, Value};

pub struct Image {
    pub generation: u8,
    pub entries: Vec<Entry>,
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5_u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

pub fn encode(generation: u8, entries: &[Entry]) -> Vec<u8> {
    let count = u8::try_from(entries.len()).unwrap_or(u8::MAX);
    let mut out = vec![generation, count];
    for (key, value) in entries {
        let vlen = value.as_ref().map_or(0, Value::width);
        out.push((key.width() << 4) | vlen);
        out.extend_from_slice(key.as_str().as_bytes());
        if let Some(value) = value {
            out.extend_from_slice(value.as_str().as_bytes());
        }
    }
    let sum = checksum(&out);
    out.extend_from_slice(&sum.to_be_bytes());
    out
}

pub fn decode(bytes: &[u8]) -> Option<(Image, usize)> {
    let generation = *bytes.first()?;
    let count = *bytes.get(1)?;
    let mut pos = 2;
    let mut entries = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let header = *bytes.get(pos)?;
        let klen = usize::from(header >> 4);
        let vlen = usize::from(header & 0x0f);
        let key_at = pos + 1;
        let key = Key::parse(std::str::from_utf8(bytes.get(key_at..key_at + klen)?).ok()?)?;
        let value_at = key_at + klen;
        let value_bytes = bytes.get(value_at..value_at + vlen)?;
        let value = if vlen == 0 {
            None
        } else {
            Some(Value::parse(std::str::from_utf8(value_bytes).ok()?)?)
        };
        pos = value_at + vlen;
        entries.push((key, value));
    }
    let stored = <[u8; 4]>::try_from(bytes.get(pos..pos + 4)?).ok()?;
    (checksum(bytes.get(..pos)?) == u32::from_be_bytes(stored)).then_some((
        Image {
            generation,
            entries,
        },
        pos + 4,
    ))
}

pub fn read_log(bytes: &[u8], generation: u8) -> (Vec<Vec<Entry>>, usize) {
    let mut batches = Vec::new();
    let mut valid = 0;
    while let Some(rest) = bytes.get(valid..) {
        match decode(rest) {
            Some((image, used)) if image.generation == generation && !image.entries.is_empty() => {
                batches.push(image.entries);
                valid += used;
            }
            _ => break,
        }
    }
    (batches, valid)
}

use crate::model::{Entry, Key, Value};

#[derive(Debug)]
pub enum Request {
    Open,
    Get(Key),
    Change(Vec<Entry>),
}

impl Request {
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split(' ');
        let request = match words.next()? {
            "open" => Self::Open,
            "get" => Self::Get(Key::parse(words.next()?)?),
            "put" => {
                let key = Key::parse(words.next()?)?;
                let value = Value::parse(words.next()?)?;
                Self::Change(vec![(key, Some(value))])
            }
            "del" => {
                let key = Key::parse(words.next()?)?;
                Self::Change(vec![(key, None)])
            }
            "batch" => {
                let count: usize = words.next()?.parse().ok()?;
                if !(1..=6).contains(&count) {
                    return None;
                }
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let key = Key::parse(words.next()?)?;
                    let text = words.next()?;
                    let value = if text == "-" {
                        None
                    } else {
                        Some(Value::parse(text)?)
                    };
                    entries.push((key, value));
                }
                Self::Change(entries)
            }
            _ => return None,
        };
        words.next().is_none().then_some(request)
    }
}

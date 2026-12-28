#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value(String);

pub type Entry = (Key, Option<Value>);

fn is_word(text: &str) -> bool {
    (1..=8).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

fn width(text: &str) -> u8 {
    u8::try_from(text.len()).unwrap_or(u8::MAX)
}

impl Key {
    pub fn parse(text: &str) -> Option<Self> {
        is_word(text).then_some(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn width(&self) -> u8 {
        width(&self.0)
    }
}

impl Value {
    pub fn parse(text: &str) -> Option<Self> {
        is_word(text).then_some(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn width(&self) -> u8 {
        width(&self.0)
    }
}

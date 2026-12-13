//! Strict package JSON parsing: duplicate keys, floats and nesting past
//! `MAX_DEPTH` are refused, under a budget the request can cancel.
use super::{Budget, MAX_DEPTH};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    Malformed,
    NonObject,
    DuplicateKey,
    ResourceLimit,
    InvalidNumber,
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "The package body is malformed JSON",
            Self::NonObject => "The package body must be an object",
            Self::DuplicateKey => "The package contains a duplicate JSON key",
            Self::ResourceLimit => "The package exceeds a resource limit",
            Self::InvalidNumber => "The package contains an unsupported number",
        })
    }
}
impl std::error::Error for ParseError {}

struct Parser<'a> {
    budget: &'a Budget,
    fault: Option<ParseError>,
}
impl Parser<'_> {
    fn fail<E: de::Error>(&mut self, fault: ParseError) -> E {
        self.fault = Some(fault);
        E::custom("Invalid bounded package JSON")
    }
    fn node<E: de::Error>(&mut self, depth: usize) -> std::result::Result<(), E> {
        if depth > MAX_DEPTH || self.budget.check().is_err() {
            return Err(self.fail(ParseError::ResourceLimit));
        }
        Ok(())
    }
}
struct Seed<'a, 'b> {
    parser: &'a mut Parser<'b>,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for Seed<'_, '_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Value, D::Error> {
        self.parser.node(self.depth)?;
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_, '_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded metadata JSON")
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Value, E> {
        Err(self.parser.fail(ParseError::InvalidNumber))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.into()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(Seed {
            parser: self.parser,
            depth: self.depth + 1,
        })? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            self.parser.node(self.depth + 1)?;
            if values.contains_key(&key) {
                return Err(self.parser.fail(ParseError::DuplicateKey));
            }
            let value = map.next_value_seed(Seed {
                parser: self.parser,
                depth: self.depth + 1,
            })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}
pub(super) fn parse(raw: &[u8], budget: &Budget) -> std::result::Result<Value, ParseError> {
    budget.check()?;
    let mut parser = Parser {
        budget,
        fault: None,
    };
    let mut deserializer = serde_json::Deserializer::from_slice(raw);
    let value = Seed {
        parser: &mut parser,
        depth: 1,
    }
    .deserialize(&mut deserializer)
    .map_err(|_| parser.fault.unwrap_or(ParseError::Malformed))?;
    deserializer.end().map_err(|_| ParseError::Malformed)?;
    budget.check()?;
    if !value.is_object() {
        return Err(ParseError::NonObject);
    }
    Ok(value)
}
/// Shared by the raw HTTP path and CLI. Never erase duplicate keys into Value.
pub fn parse_bytes(raw: &[u8]) -> std::result::Result<Value, ParseError> {
    parse(raw, &Budget::new())
}

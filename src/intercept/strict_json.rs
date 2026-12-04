use std::collections::HashSet;
use std::fmt;

use anyhow::{Result, bail};
use serde::de::{
    Deserialize, DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor,
};
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;

use std::io::Write;

const DEFAULT_INDENT: &[u8] = b"  ";
const MAX_INDENT_BYTES: usize = 16;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn sorted_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted_value(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted_value).collect()),
        other => other,
    }
}

pub(crate) fn canonical_json_sha256(value: &Value) -> Result<String> {
    let bytes = serde_json::to_vec(&sorted_value(value.clone()))?;
    Ok(sha256_hex(&bytes))
}

struct NoDupSeed;

impl<'de> DeserializeSeed<'de> for NoDupSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct NoDupVisitor;

        impl<'de> Visitor<'de> for NoDupVisitor {
            type Value = ();

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("valid JSON without duplicate keys")
            }

            fn visit_bool<E>(self, _: bool) -> Result<(), E> {
                Ok(())
            }

            fn visit_i64<E>(self, _: i64) -> Result<(), E> {
                Ok(())
            }

            fn visit_u64<E>(self, _: u64) -> Result<(), E> {
                Ok(())
            }

            fn visit_f64<E>(self, _: f64) -> Result<(), E> {
                Ok(())
            }

            fn visit_str<E>(self, _: &str) -> Result<(), E> {
                Ok(())
            }

            fn visit_unit<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while seq.next_element_seed(NoDupSeed)?.is_some() {}
                Ok(())
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                let mut seen = HashSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key) {
                        return Err(A::Error::custom("duplicate key"));
                    }
                    map.next_value_seed(NoDupSeed)?;
                }
                Ok(())
            }
        }

        deserializer.deserialize_any(NoDupVisitor)
    }
}

pub(crate) fn validate_no_duplicate_keys(bytes: &[u8], label: &str) -> Result<()> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    NoDupSeed
        .deserialize(&mut de)
        .and_then(|()| de.end())
        .map_err(|err| {
            if err.to_string().contains("duplicate key") {
                anyhow::anyhow!("{label} contains a duplicate JSON key")
            } else {
                anyhow::anyhow!(
                    "{label} is not valid JSON (line {}, column {})",
                    err.line(),
                    err.column()
                )
            }
        })
}

pub(crate) struct OrderedMap(pub(crate) Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for OrderedMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = OrderedMap;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedMap, A::Error> {
                let mut seen = HashSet::new();
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    if !seen.insert(key.clone()) {
                        return Err(A::Error::custom("duplicate key"));
                    }
                    entries.push((key, value));
                }
                Ok(OrderedMap(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

pub(crate) enum JsonSlot {
    Raw(Box<RawValue>),
    Value(Value),
    Ordered(Vec<(String, Box<RawValue>)>),
}

impl Serialize for JsonSlot {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Raw(raw) => raw.serialize(serializer),
            Self::Value(val) => val.serialize(serializer),
            Self::Ordered(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

pub(crate) struct StrictObjectDoc {
    pub(crate) entries: Vec<(String, JsonSlot)>,
    pub(crate) indent: Vec<u8>,
    pub(crate) trailing_newline: bool,
}

impl StrictObjectDoc {
    pub(crate) fn empty() -> Self {
        Self {
            entries: Vec::new(),
            indent: DEFAULT_INDENT.to_vec(),
            trailing_newline: true,
        }
    }

    pub(crate) fn parse(bytes: &[u8], label: &str) -> Result<Self> {
        validate_no_duplicate_keys(bytes, label)?;
        let top: OrderedMap = serde_json::from_slice(bytes).map_err(|err| {
            if err.to_string().contains("duplicate key") {
                anyhow::anyhow!("{label} contains a duplicate JSON key")
            } else {
                anyhow::anyhow!(
                    "{label} is not a JSON object (line {}, column {})",
                    err.line(),
                    err.column()
                )
            }
        })?;
        let entries = top
            .0
            .into_iter()
            .map(|(k, v)| (k, JsonSlot::Raw(v)))
            .collect();
        Ok(Self {
            entries,
            indent: detect_indent(bytes),
            trailing_newline: bytes.ends_with(b"\n"),
        })
    }

    pub(crate) fn get_raw(&self, key: &str) -> Option<&RawValue> {
        self.entries.iter().find_map(|(k, slot)| {
            if k == key
                && let JsonSlot::Raw(raw) = slot
            {
                Some(raw.as_ref())
            } else {
                None
            }
        })
    }

    pub(crate) fn set_slot(&mut self, key: &str, slot: JsonSlot) {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| k == key) {
            *existing = slot;
        } else {
            self.entries.push((key.to_owned(), slot));
        }
    }

    pub(crate) fn remove_key(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }

    pub(crate) fn to_bytes_bounded(&self, limit: u64, label: &str) -> Result<Vec<u8>> {
        struct Top<'a>(&'a [(String, JsonSlot)]);
        impl Serialize for Top<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut map = serializer.serialize_map(Some(self.0.len()))?;
                for (key, value) in self.0 {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
        struct BoundedWriter {
            buf: Vec<u8>,
            limit: usize,
            exceeded: bool,
        }
        impl Write for BoundedWriter {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                if self.buf.len().saturating_add(data.len()) > self.limit {
                    self.exceeded = true;
                    return Err(std::io::Error::other("output exceeds size limit"));
                }
                self.buf.extend_from_slice(data);
                Ok(data.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let max_bytes = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut writer = BoundedWriter {
            buf: Vec::new(),
            limit: max_bytes,
            exceeded: false,
        };
        let formatter = serde_json::ser::PrettyFormatter::with_indent(&self.indent);
        let mut serializer = serde_json::Serializer::with_formatter(&mut writer, formatter);
        let serialized = Top(&self.entries).serialize(&mut serializer);
        if writer.exceeded {
            bail!("{label} exceeds size limit");
        }
        serialized?;
        if self.trailing_newline {
            if writer.buf.len() >= max_bytes {
                bail!("{label} exceeds size limit");
            }
            writer.buf.push(b'\n');
        }
        Ok(writer.buf)
    }
}

pub(crate) fn parse_object_raw(raw: &RawValue, label: &str) -> Result<OrderedMap> {
    serde_json::from_str::<OrderedMap>(raw.get())
        .map_err(|_| anyhow::anyhow!("{label} must be a JSON object"))
}

pub(crate) fn parse_value_object(
    raw: &RawValue,
    label: &str,
) -> Result<serde_json::Map<String, Value>> {
    match serde_json::from_str::<Value>(raw.get()) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => bail!("{label} must be a JSON object"),
        Err(_) => bail!("{label} is not valid JSON"),
    }
}

fn detect_indent(bytes: &[u8]) -> Vec<u8> {
    bytes
        .split(|byte| *byte == b'\n')
        .find_map(|line| {
            let width = line
                .iter()
                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                .count();
            let content = line.get(width..)?;
            let indented = width > 0 && !content.iter().all(u8::is_ascii_whitespace);
            if indented {
                Some(if width <= MAX_INDENT_BYTES {
                    &line[..width]
                } else {
                    DEFAULT_INDENT
                })
            } else {
                None
            }
        })
        .unwrap_or(DEFAULT_INDENT)
        .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_serializer_caps_indent_and_stops_at_limit() {
        let huge_indent = " ".repeat(100_000);
        let input = format!("{{\n{huge_indent}\"a\": 1\n}}\n");
        let mut doc = StrictObjectDoc::parse(input.as_bytes(), "input.json").unwrap();
        assert_eq!(doc.indent, DEFAULT_INDENT);

        let mut big = serde_json::Map::new();
        for i in 0..200 {
            big.insert(format!("k{i}"), serde_json::json!({"nested": "value"}));
        }
        doc.set_slot("mcpServers", JsonSlot::Value(Value::Object(big)));

        let out = doc.to_bytes_bounded(64 * 1024, "input.json").unwrap();
        assert!(out.len() < 16 * 1024);

        let err = doc.to_bytes_bounded(128, "input.json").unwrap_err();
        assert!(err.to_string().contains("exceeds size limit"));
    }
}

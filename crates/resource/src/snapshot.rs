use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Error, names};

pub const VERSION: u32 = 1;
// Small snapshots can scan names without allocating a second collection.
const NAME_INDEX_THRESHOLD: usize = 32;
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub bytes: usize,
    pub records: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 8 * 1024 * 1024,
            records: 4096,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub name: String,
    pub schema: String,
    pub key: Value,
    pub result: Outcome,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "state",
    content = "value",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub(crate) enum Outcome {
    Ready(Value),
    Failed(Value),
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u32,
    records: Vec<Record>,
}

#[derive(Serialize)]
struct RefWire<'a> {
    version: u32,
    records: &'a [Record],
}

struct ByteCounter {
    bytes: usize,
    limit: usize,
    overflowed: bool,
}
impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self
            .bytes
            .checked_add(buf.len())
            .filter(|total| *total <= self.limit)
        {
            Some(total) => {
                self.bytes = total;
                Ok(buf.len())
            }
            None => {
                self.overflowed = true;
                Err(std::io::Error::other("snapshot byte limit exceeded"))
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// JSON values are decoded only when a resource explicitly binds its name and
/// schema. Keys are application data, never RuntimeId/NodeId or DOM paths.
#[derive(Clone, Debug)]
pub struct Snapshot {
    records: Vec<Record>,
    limits: Limits,
    seeded_bytes: Option<usize>,
    seeded_names: Option<HashSet<String>>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}
impl Snapshot {
    pub fn new(limits: Limits) -> Self {
        Self {
            records: Vec::new(),
            limits,
            seeded_bytes: None,
            seeded_names: None,
        }
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn limits(&self) -> Limits {
        self.limits
    }
    pub fn from_json(json: &str, limits: Limits) -> Result<Self, Error> {
        if json.len() > limits.bytes {
            return Err(Error::Limit("snapshot bytes"));
        }
        let wire: Wire = serde_json::from_str(json)?;
        if wire.version != VERSION {
            return Err(Error::Version(wire.version));
        }
        let snapshot = Self {
            records: wire.records,
            ..Self::new(limits)
        };
        snapshot.validate()?;
        Ok(snapshot)
    }
    pub(crate) fn from_records(records: Vec<Record>, limits: Limits) -> Result<Self, Error> {
        let mut snapshot = Self {
            records,
            ..Self::new(limits)
        };
        snapshot.validate_wire_size()?;
        Ok(snapshot)
    }
    pub(crate) fn into_records(self) -> Vec<Record> {
        self.records
    }
    pub fn to_json(&self) -> Result<String, Error> {
        self.validate()?;
        let capacity = self.seeded_bytes.unwrap_or(32).min(self.limits.bytes);
        let mut buf = Vec::with_capacity(capacity);
        serde_json::to_writer(
            &mut buf,
            &RefWire {
                version: VERSION,
                records: &self.records,
            },
        )?;
        if buf.len() > self.limits.bytes {
            return Err(Error::Limit("snapshot bytes"));
        }
        Ok(String::from_utf8(buf).expect("serde_json emits valid UTF-8"))
    }
    pub(crate) fn validate_wire_size(&mut self) -> Result<usize, Error> {
        if let Some(bytes) = self.seeded_bytes {
            if bytes > self.limits.bytes {
                return Err(Error::Limit("snapshot bytes"));
            }
            return Ok(bytes);
        }
        self.validate()?;
        let mut counter = ByteCounter {
            bytes: 0,
            limit: self.limits.bytes,
            overflowed: false,
        };
        if let Err(error) = serde_json::to_writer(
            &mut counter,
            &RefWire {
                version: VERSION,
                records: &self.records,
            },
        ) {
            if counter.overflowed {
                return Err(Error::Limit("snapshot bytes"));
            }
            return Err(error.into());
        }
        self.seeded_bytes = Some(counter.bytes);
        Ok(counter.bytes)
    }
    /// Encode prefetched request data. Serializing is explicit: arbitrary Cages
    /// and resources that were not registered never enter the payload.
    pub fn seed<K: Serialize, T: Serialize, E: Serialize>(
        &mut self,
        name: &str,
        schema: &str,
        key: &K,
        result: Result<&T, &E>,
    ) -> Result<(), Error> {
        names(name, schema)?;
        let duplicate = if self.records.len() < NAME_INDEX_THRESHOLD {
            self.records.iter().any(|record| record.name == name)
        } else {
            self.seeded_names
                .get_or_insert_with(|| {
                    self.records
                        .iter()
                        .map(|record| record.name.clone())
                        .collect()
                })
                .contains(name)
        };
        if duplicate {
            return Err(Error::Duplicate(name.into()));
        }
        if self.records.len() >= self.limits.records {
            return Err(Error::Limit("snapshot records"));
        }
        let record = encode(name, schema, key, result)?;
        // Imported and registry-built snapshots can start with existing records.
        // Measure their canonical wire representation once, on the first seed.
        let previous = self.validate_wire_size()?;
        let mut record_counter = ByteCounter {
            bytes: 0,
            limit: self.limits.bytes,
            overflowed: false,
        };
        if let Err(error) = serde_json::to_writer(&mut record_counter, &record) {
            if record_counter.overflowed {
                return Err(Error::Limit("snapshot bytes"));
            }
            return Err(error.into());
        }
        let bytes = previous
            .checked_add(usize::from(!self.records.is_empty()))
            .and_then(|base| base.checked_add(record_counter.bytes))
            .filter(|bytes| *bytes <= self.limits.bytes)
            .ok_or(Error::Limit("snapshot bytes"))?;
        if let Some(names) = &mut self.seeded_names {
            names.insert(record.name.clone());
        }
        self.records.push(record);
        self.seeded_bytes = Some(bytes);
        Ok(())
    }
    fn validate(&self) -> Result<(), Error> {
        if self.records.len() > self.limits.records {
            return Err(Error::Limit("snapshot records"));
        }
        let mut names_seen = BTreeSet::new();
        for record in &self.records {
            names(&record.name, &record.schema)?;
            if !names_seen.insert(&record.name) {
                return Err(Error::Duplicate(record.name.clone()));
            }
        }
        Ok(())
    }
}
pub(crate) fn encode<K: Serialize, T: Serialize, E: Serialize>(
    name: &str,
    schema: &str,
    key: &K,
    result: Result<&T, &E>,
) -> Result<Record, Error> {
    Ok(Record {
        name: name.into(),
        schema: schema.into(),
        key: serde_json::to_value(key)?,
        result: match result {
            Ok(value) => Outcome::Ready(serde_json::to_value(value)?),
            Err(error) => Outcome::Failed(serde_json::to_value(error)?),
        },
    })
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn incremental_budget_matches_canonical_json_after_import_and_rejection() {
        let mut sample = Snapshot::default();
        let seed = |s: &mut Snapshot, name: &str, text: &str| {
            s.seed::<_, _, ()>(name, "v1", &name, Ok(&text))
        };
        seed(&mut sample, "first", "中文\\\"").unwrap();
        let imported = sample.to_json().unwrap();
        seed(&mut sample, "second", "🦀").unwrap();
        let expected = sample.to_json().unwrap();
        let limits = Limits {
            bytes: expected.len(),
            ..Limits::default()
        };
        let mut actual = Snapshot::from_json(&imported, limits).unwrap();
        assert!(seed(&mut actual, "second", "🦀x").is_err());
        seed(&mut actual, "second", "🦀").unwrap();
        assert_eq!(actual.to_json().unwrap(), expected);
    }
}

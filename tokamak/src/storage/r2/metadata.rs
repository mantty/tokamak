//! The metadata a write gives an object, and the limit on its size.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use tokamak_macros::JsType;

use super::failure::Failure;

/// The largest custom metadata, as `serialized_length` measures it.
const MAX_METADATA_SIZE: usize = 8192;

/// JSON text, serialized as the value it encodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Json(pub(super) String);

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value: &RawValue = serde_json::from_str(&self.0).map_err(serde::ser::Error::custom)?;
        value.serialize(serializer)
    }
}

/// JSON the JavaScript binding wrote, whose shape Rust does not read.
impl crate::typescript_types::JsType for Json {
    fn typescript(_: &mut crate::typescript_types::Types) -> String {
        "unknown".to_owned()
    }
}

impl Json {
    pub(super) fn empty_object() -> Self {
        Self("{}".to_owned())
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Box::<RawValue>::deserialize(deserializer).map(|value| Self(value.get().to_owned()))
    }
}

/// The metadata a write gives an object.
#[derive(Clone, Debug, Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ObjectMetadata {
    #[serde(default = "Json::empty_object")]
    pub(super) http_metadata: Json,
    #[serde(default = "Json::empty_object")]
    pub(super) custom_metadata: Json,
    #[serde(default = "standard_storage_class")]
    pub(super) storage_class: String,
}

fn standard_storage_class() -> String {
    "Standard".to_owned()
}

impl ObjectMetadata {
    /// Fails when the custom metadata exceeds R2's limit on its names and
    /// values.
    pub(super) fn validate(&self) -> Result<(), Failure> {
        let fields: BTreeMap<String, String> = serde_json::from_str(&self.custom_metadata.0)?;
        let size: usize = fields
            .iter()
            .map(|(name, value)| serialized_length(name) + serialized_length(value))
            .sum();
        if size > MAX_METADATA_SIZE {
            return Err(Failure::MetadataTooLarge);
        }
        Ok(())
    }
}

/// The bytes the runtime stores `text` in: one per character when every
/// character fits in a byte, otherwise two per UTF-16 unit.
fn serialized_length(text: &str) -> usize {
    if text.chars().all(|character| u32::from(character) < 256) {
        text.chars().count()
    } else {
        text.encode_utf16().count() * 2
    }
}

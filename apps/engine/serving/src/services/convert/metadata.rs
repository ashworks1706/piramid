//! Metadata from JSON and back.

use std::collections::HashMap;

use piramid_core::error::Result;
use piramid_core::metadata::{Metadata, MetadataValue};
use piramid_core::validation::invalid_request;
use serde_json::{Number, Value};

/// Convert a JSON object to [Metadata], rejecting nested objects and out-of-range numbers.
pub fn json_to_metadata(json: HashMap<String, Value>) -> Result<Metadata> {
    json.into_iter()
        .map(|(field, value)| {
            let value = json_to_metadata_value(&field, value)?;
            Ok((field, value))
        })
        .collect()
}

// two cases are fine: no metadata at all, or one for every item. everything else is a mistake of
// the caller, because we cant know which ones they left out.
/// Convert the metadata list of a request that holds count items, either empty or one per item.
///
/// item_name names the items in the error message, such as vectors or texts.
pub fn parse_metadata_list(
    list: Vec<HashMap<String, Value>>,
    count: usize,
    item_name: &str,
) -> Result<Vec<Metadata>> {
    if list.is_empty() {
        return Ok(vec![Metadata::new(); count]);
    }
    if list.len() != count {
        return Err(invalid_request(format!(
            "metadata length mismatch: {count} {item_name}, {} metadata entries",
            list.len()
        )));
    }
    list.into_iter().map(json_to_metadata).collect()
}

/// Convert [Metadata] to a JSON object.
pub fn metadata_to_json(metadata: &Metadata) -> HashMap<String, Value> {
    metadata
        .iter()
        .map(|(field, value)| (field.clone(), metadata_value_to_json(value)))
        .collect()
}

/// Convert one JSON value to a [MetadataValue], rejecting shapes metadata cannot hold.
pub(super) fn json_to_metadata_value(field: &str, value: Value) -> Result<MetadataValue> {
    match value {
        Value::String(text) => Ok(MetadataValue::String(text)),
        Value::Bool(flag) => Ok(MetadataValue::Boolean(flag)),
        Value::Null => Ok(MetadataValue::Null),
        Value::Number(number) => json_to_number(field, &number),
        Value::Array(items) => {
            let values = items
                .into_iter()
                .map(|item| json_to_metadata_value(field, item))
                .collect::<Result<Vec<_>>>()?;
            Ok(MetadataValue::Array(values))
        }
        Value::Object(_) => Err(invalid_request(format!(
            "metadata field '{field}' is an object; metadata holds scalars and arrays only"
        ))),
    }
}

fn json_to_number(field: &str, number: &Number) -> Result<MetadataValue> {
    // first try a whole number, then a float. 5 and 5.0 are different things for json, and as a
    // float big ids would lose their last digits.
    if let Some(integer) = number.as_i64() {
        return Ok(MetadataValue::Integer(integer));
    }
    if let Some(float) = number.as_f64() {
        return Ok(MetadataValue::Float(float));
    }
    Err(invalid_request(format!(
        "metadata field '{field}' holds a number outside the i64 and f64 ranges"
    )))
}

fn metadata_value_to_json(value: &MetadataValue) -> Value {
    match value {
        MetadataValue::String(text) => Value::String(text.clone()),
        MetadataValue::Integer(integer) => serde_json::json!(*integer),
        MetadataValue::Float(float) => serde_json::json!(*float),
        MetadataValue::Boolean(flag) => Value::Bool(*flag),
        MetadataValue::Null => Value::Null,
        MetadataValue::Array(items) => {
            Value::Array(items.iter().map(metadata_value_to_json).collect())
        }
    }
}

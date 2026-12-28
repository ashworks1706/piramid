//! Reading the filter of a search request.

use piramid_core::error::Result;
use piramid_core::metadata::{Filter, MetadataValue};
use piramid_core::validation::invalid_request;
use serde_json::Value;

use super::metadata::json_to_metadata_value;
use crate::services::api::FilterRequest;

/// Build a [Filter] from a map of field name to operator and value.
pub fn parse_filter(request: Option<FilterRequest>) -> Result<Option<Filter>> {
    let Some(request) = request else {
        return Ok(None);
    };

    let mut filter = Filter::new();
    for (field, conditions) in request {
        for (operator, value) in conditions {
            filter = add_condition(filter, &field, &operator, value)?;
        }
    }
    Ok(Some(filter))
}

/// Adds one condition, such as year gte 2020, to a filter.
fn add_condition(filter: Filter, field: &str, operator: &str, value: Value) -> Result<Filter> {
    Ok(match operator {
        "eq" => filter.eq(field, json_to_metadata_value(field, value)?),
        "ne" => filter.ne(field, json_to_metadata_value(field, value)?),
        "gt" => filter.gt(field, parse_number(field, operator, value)?),
        "gte" => filter.gte(field, parse_number(field, operator, value)?),
        "lt" => filter.lt(field, parse_number(field, operator, value)?),
        "lte" => filter.lte(field, parse_number(field, operator, value)?),
        "in" => filter.is_in(field, parse_list(field, value)?),
        unknown => {
            return Err(invalid_request(format!(
                "Unknown filter operator '{unknown}' on '{field}'. \
                 Expected eq, ne, gt, gte, lt, lte, or in"
            )))
        }
    })
}

// is "apple" bigger than 5? nobody knows. so the bigger/smaller operators only take numbers.
fn parse_number(field: &str, operator: &str, value: Value) -> Result<MetadataValue> {
    let value = json_to_metadata_value(field, value)?;
    match value {
        MetadataValue::Integer(_) | MetadataValue::Float(_) => Ok(value),
        _ => Err(invalid_request(format!(
            "filter '{field}.{operator}' expects a number"
        ))),
    }
}

fn parse_list(field: &str, value: Value) -> Result<Vec<MetadataValue>> {
    let Value::Array(items) = value else {
        return Err(invalid_request(format!(
            "filter '{field}.in' expects an array"
        )));
    };
    items
        .into_iter()
        .map(|item| json_to_metadata_value(field, item))
        .collect()
}

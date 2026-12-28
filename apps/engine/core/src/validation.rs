//! Input validation for vectors, text, names, and batch sizes.

use crate::error::{PiramidError, Result, ServerError};

/// Longest text one document may hold.
const MAX_TEXT_BYTES: usize = 1_000_000;

/// Longest collection name.
const MAX_COLLECTION_NAME_BYTES: usize = 255;

/// The error for a request that asks for something impossible, with the reason.
pub fn invalid_request(reason: impl Into<String>) -> PiramidError {
    ServerError::InvalidRequest(reason.into()).into()
}

// one NaN is like poison: everything you calculate with it is also NaN. so keep it out at the
// door, later you would never find where it came from.
/// Reject empty vectors and any non-finite component.
pub fn validate_vector(vector: &[f32]) -> Result<()> {
    if vector.is_empty() {
        return Err(invalid_request("Vector cannot be empty"));
    }

    for (index, &value) in vector.iter().enumerate() {
        if value.is_nan() {
            return Err(invalid_request(format!(
                "Vector contains NaN at index {index}"
            )));
        }
        if value.is_infinite() {
            return Err(invalid_request(format!(
                "Vector contains Infinity at index {index}"
            )));
        }
    }

    Ok(())
}

/// Validate every vector in a batch.
pub fn validate_vectors(vectors: &[Vec<f32>]) -> Result<()> {
    for (index, vector) in vectors.iter().enumerate() {
        validate_vector(vector).map_err(|error| {
            ServerError::InvalidRequest(format!("Vector at index {index}: {error}"))
        })?;
    }
    Ok(())
}

/// Reject a vector with zero magnitude, which has no cosine similarity to anything.
pub fn validate_cosine_magnitude(vector: &[f32]) -> Result<()> {
    if vector.iter().map(|&x| x * x).sum::<f32>() == 0.0 {
        return Err(invalid_request(
            "Vector has zero magnitude, cosine similarity is undefined",
        ));
    }
    Ok(())
}

/// Scale a vector to unit length. A zero or non-finite magnitude is an error.
pub fn normalize_vector(vector: &[f32]) -> Result<Vec<f32>> {
    let magnitude: f32 = vector.iter().map(|&x| x * x).sum::<f32>().sqrt();

    if magnitude == 0.0 || !magnitude.is_finite() {
        return Err(invalid_request(
            "vector has zero or non-finite magnitude and cannot be normalized",
        ));
    }

    Ok(vector.iter().map(|&x| x / magnitude).collect())
}

/// Check a vector against the collection's dimensionality.
pub fn validate_dimensions(vector: &[f32], expected_dim: usize) -> Result<()> {
    if vector.len() != expected_dim {
        return Err(invalid_request(format!(
            "Vector dimension mismatch: expected {}, got {}",
            expected_dim,
            vector.len()
        )));
    }
    Ok(())
}

/// Reject text above the size limit.
pub fn validate_text(text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(invalid_request("Text cannot be empty"));
    }

    if text.len() > MAX_TEXT_BYTES {
        return Err(invalid_request(format!(
            "Text too large: {} bytes (max 1MB)",
            text.len()
        )));
    }

    Ok(())
}

// the name becomes a file name. so with "../../etc/passwd" somebody could write outside of our
// folder. only letters, numbers, _ and - and the problem is gone.
/// Restricted to characters safe as a filename stem on every platform.
pub fn validate_collection_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(invalid_request("Collection name cannot be empty"));
    }

    if name.len() > MAX_COLLECTION_NAME_BYTES {
        return Err(invalid_request("Collection name too long (max 255 chars)"));
    }

    let is_allowed = |letter: char| letter.is_alphanumeric() || letter == '_' || letter == '-';
    if !name.chars().all(is_allowed) {
        return Err(invalid_request(
            "Collection name can only contain alphanumeric characters, underscores, and hyphens",
        ));
    }

    Ok(())
}

/// Reject an empty batch and a batch above max_size.
pub fn validate_batch_size(size: usize, max_size: usize, operation: &str) -> Result<()> {
    if size == 0 {
        return Err(invalid_request(format!(
            "{operation} batch cannot be empty"
        )));
    }

    if size > max_size {
        return Err(invalid_request(format!(
            "{operation} batch too large: {size} items (max {max_size})"
        )));
    }

    Ok(())
}

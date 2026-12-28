//! The stored form of a compressed vector, whichever encoding wrote it.

use serde::{Deserialize, Serialize};

use crate::compute::error::{ComputeError, ComputeResult};
use crate::compute::quantization::{ProductQuantizedVector, ScalarQuantizedVector};

/// Which encoding a stored vector uses.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum QuantizationKind {
    /// One min/max pair for the whole vector.
    Scalar,
    /// A code per block; see [ProductQuantizedVector].
    Pq,
}

/// A stored vector in whichever encoding was configured when it was written.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuantizedVector {
    /// Scalar codes; empty for a PQ vector.
    pub values: Vec<i8>,
    /// Scalar range minimum.
    pub min: f32,
    /// Scalar range maximum.
    pub max: f32,
    /// The PQ payload, when kind is [QuantizationKind::Pq].
    pub pq: Option<ProductQuantizedVector>,
    /// Which encoding the values and pq fields hold.
    pub kind: QuantizationKind,
}

impl QuantizedVector {
    /// Quantize to one code per dimension over a single min/max range.
    pub fn scalar(vector: &[f32]) -> Self {
        let scalar = ScalarQuantizedVector::from_f32(vector);
        QuantizedVector {
            values: scalar.values,
            min: scalar.min,
            max: scalar.max,
            pq: None,
            kind: QuantizationKind::Scalar,
        }
    }

    /// Quantizes block by block into subquantizers blocks, erroring on a bad count.
    pub fn pq(vector: &[f32], subquantizers: usize) -> ComputeResult<Self> {
        let pq = ProductQuantizedVector::from_f32(vector, subquantizers)?;
        Ok(QuantizedVector {
            values: Vec::new(),
            min: 0.0,
            max: 0.0,
            pq: Some(pq),
            kind: QuantizationKind::Pq,
        })
    }

    /// Decode, erroring when the encoding is internally inconsistent.
    pub fn to_f32(&self) -> ComputeResult<Vec<f32>> {
        match self.kind {
            QuantizationKind::Scalar => Ok(ScalarQuantizedVector {
                values: self.values.clone(),
                min: self.min,
                max: self.max,
            }
            .to_f32()),
            QuantizationKind::Pq => {
                let pq = self.pq.as_ref().ok_or_else(|| {
                    ComputeError::InvalidEncoding(
                        "vector is marked as PQ but has no PQ payload".into(),
                    )
                })?;
                pq.to_f32()
            }
        }
    }

    /// Width of the vector this encodes, or None if the encoding is inconsistent.
    pub fn dim(&self) -> Option<usize> {
        match self.kind {
            QuantizationKind::Scalar => Some(self.values.len()),
            QuantizationKind::Pq => self.pq.as_ref().map(ProductQuantizedVector::dim),
        }
    }
}

//! Product quantization: the vector is cut into blocks and each block has its own min/max range.

// one min/max for everything has a weak spot: one huge number stretches the range, and all the
// small ones land on the same few steps. so the second way cuts the vector in blocks and every
// block gets its own min/max.

use serde::{Deserialize, Serialize};

use crate::compute::error::{ComputeError, ComputeResult};

/// Highest code; the lowest is 0.
const MAX_CODE: f32 = 255.0;

/// Per-block codes with their own min/max pairs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductQuantizedVector {
    /// One code per dimension, block by block.
    pub codes: Vec<u8>,
    /// Smallest value per block.
    pub block_mins: Vec<f32>,
    /// Largest value per block.
    pub block_maxs: Vec<f32>,
    /// Original vector width.
    pub dim: usize,
    /// Number of blocks the vector was split into.
    pub subquantizers: usize,
}

impl ProductQuantizedVector {
    /// Quantizes block by block into the requested number of blocks, erroring on a bad count.
    pub fn from_f32(vector: &[f32], subquantizers: usize) -> ComputeResult<Self> {
        if vector.is_empty() {
            return Ok(ProductQuantizedVector {
                codes: Vec::new(),
                block_mins: Vec::new(),
                block_maxs: Vec::new(),
                dim: 0,
                subquantizers: 0,
            });
        }

        let dim = vector.len();
        if subquantizers == 0 || subquantizers > dim {
            return Err(ComputeError::InvalidEncoding(format!(
                "pq subquantizers {subquantizers} must be between 1 and the dimension {dim}"
            )));
        }
        // rounded up, so with 10 numbers and 4 blocks its 3 + 3 + 3 + 1. the last one can be
        // shorter, and sometimes there is nothing left for it at all, then there are fewer blocks.
        let block_len = dim.div_ceil(subquantizers);

        let mut codes = Vec::with_capacity(dim);
        let mut block_mins = Vec::with_capacity(subquantizers);
        let mut block_maxs = Vec::with_capacity(subquantizers);

        for block in vector.chunks(block_len) {
            let block_min = block.iter().copied().fold(f32::INFINITY, f32::min);
            let block_max = block.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            block_mins.push(block_min);
            block_maxs.push(block_max);

            let range = (block_max - block_min).max(f32::EPSILON);
            for &value in block {
                let normalized = (value - block_min) / range;
                let code = (normalized * MAX_CODE).round().clamp(0.0, MAX_CODE);
                codes.push(code as u8);
            }
        }

        Ok(ProductQuantizedVector {
            codes,
            block_mins,
            block_maxs,
            dim,
            subquantizers,
        })
    }

    /// Decode, erroring when the encoding is internally inconsistent.
    pub fn to_f32(&self) -> ComputeResult<Vec<f32>> {
        if self.codes.is_empty() || self.subquantizers == 0 {
            if self.dim == 0 {
                return Ok(Vec::new());
            }
            return Err(ComputeError::InvalidEncoding(
                "PQ vector has no codes or subquantizers for non-empty dimension".into(),
            ));
        }
        if self.block_mins.len() < self.subquantizers || self.block_maxs.len() < self.subquantizers
        {
            return Err(ComputeError::InvalidEncoding(
                "PQ vector block metadata is shorter than subquantizer count".into(),
            ));
        }

        let mut values = Vec::with_capacity(self.dim);
        let block_len = self.dim.div_ceil(self.subquantizers);

        for block_index in 0..self.subquantizers {
            let start = block_index * block_len;
            if start >= self.dim {
                break;
            }
            let end = (start + block_len).min(self.dim);
            let block_min = self.block_mins[block_index];
            let block_max = self.block_maxs[block_index];
            let range = (block_max - block_min).max(f32::EPSILON);

            let codes = self.codes.get(start..end).ok_or_else(|| {
                ComputeError::InvalidEncoding(format!(
                    "PQ vector missing codes for block {block_index}"
                ))
            })?;
            for &code in codes {
                let normalized = f32::from(code) / MAX_CODE;
                values.push(normalized * range + block_min);
            }
        }

        if values.len() != self.dim {
            return Err(ComputeError::InvalidEncoding(format!(
                "PQ vector decoded dimension mismatch: expected {}, got {}",
                self.dim,
                values.len()
            )));
        }

        Ok(values)
    }

    /// Original vector width.
    pub fn dim(&self) -> usize {
        self.dim
    }
}

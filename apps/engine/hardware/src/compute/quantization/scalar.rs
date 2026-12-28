//! Scalar quantization: one min/max range for the whole vector.

// the idea: a f32 takes 4 bytes. do we really need that much detail? take the smallest and the
// biggest number of the vector, cut the space between them in 254 steps, and save only which step
// it was. thats 1 byte -> 4x smaller, and a little bit wrong.
//
// example: min = -1, max = 1, value 0.5 -> 75% of the way -> step 64 (from -127 to 127) -> back:
// 0.5039

use serde::{Deserialize, Serialize};

/// Highest code; the lowest is its negative.
const MAX_CODE: f32 = 127.0;

/// Steps between the lowest and the highest code.
const CODE_STEPS: f32 = 2.0 * MAX_CODE;

/// One min/max pair for the whole vector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScalarQuantizedVector {
    /// One quantized code per dimension.
    pub values: Vec<i8>,
    /// Smallest value in the original vector.
    pub min: f32,
    /// Largest value in the original vector.
    pub max: f32,
}

impl ScalarQuantizedVector {
    /// Quantize to one code per dimension over a single min/max range.
    pub fn from_f32(vector: &[f32]) -> Self {
        if vector.is_empty() {
            return ScalarQuantizedVector {
                values: Vec::new(),
                min: 0.0,
                max: 0.0,
            };
        }

        let min = vector.iter().copied().fold(f32::INFINITY, f32::min);
        let max = vector.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let range = max - min;

        // all numbers are the same, so the range is 0 and we would divide by it. just remember
        // the one value.
        if range.abs() < f32::EPSILON {
            let values = vec![0i8; vector.len()];
            return ScalarQuantizedVector { values, min, max };
        }

        let values = vector
            .iter()
            .map(|&value| {
                let normalized = (value - min) / range;
                let code = normalized * CODE_STEPS - MAX_CODE;
                code.round().clamp(-MAX_CODE, MAX_CODE) as i8
            })
            .collect();
        ScalarQuantizedVector { values, min, max }
    }

    /// Reconstruct the approximate original values.
    pub fn to_f32(&self) -> Vec<f32> {
        if self.values.is_empty() {
            return Vec::new();
        }

        let range = self.max - self.min;
        if range.abs() < f32::EPSILON {
            return vec![self.min; self.values.len()];
        }

        self.values
            .iter()
            .map(|&code| {
                let normalized = (f32::from(code) + MAX_CODE) / CODE_STEPS;
                normalized * range + self.min
            })
            .collect()
    }
}

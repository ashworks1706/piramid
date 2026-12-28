//! The rotary position tables.

use candle_core::{DType, Device, Tensor};
use piramid_core::error::InferenceError;

use crate::inference::architecture::ModelSpec;
use crate::inference::backends::candle::runtime::candle_error;

// rope: turn the vector a bit for every position, like the hands of a clock. some hands are fast,
// some are slow, and together they tell you the position. cos and sin never change, so calculate
// them once for all positions.
/// The cosine and sine of every rotation angle: one row per position, one column per angle.
pub(super) fn rotary_tables(
    spec: &ModelSpec,
    dtype: DType,
    device: &Device,
) -> Result<(Tensor, Tensor), InferenceError> {
    let half = spec.head_dim / 2;
    let positions = spec.max_position_embeddings;
    let frequencies: Vec<f32> = (0..half)
        .map(|index| {
            let exponent = (2 * index) as f64 / spec.head_dim as f64;
            1.0 / spec.rope_theta.powf(exponent) as f32
        })
        .collect();
    let position_count = u32::try_from(positions).map_err(|_| {
        InferenceError::Load(format!(
            "max_position_embeddings {positions} does not fit a u32 position"
        ))
    })?;
    let build = || -> candle_core::Result<(Tensor, Tensor)> {
        let frequencies = Tensor::from_vec(frequencies, (1, half), device)?;
        let steps = Tensor::arange(0u32, position_count, device)?
            .to_dtype(DType::F32)?
            .reshape((positions, 1))?;
        let angles = steps.matmul(&frequencies)?;
        Ok((
            angles.cos()?.to_dtype(dtype)?,
            angles.sin()?.to_dtype(dtype)?,
        ))
    };
    build().map_err(candle_error)
}

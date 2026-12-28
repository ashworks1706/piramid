//! Compressed vector representations: one file per encoding, and the stored form that holds either.

mod product;
mod scalar;
mod stored;

pub use product::ProductQuantizedVector;
pub use scalar::ScalarQuantizedVector;
pub use stored::{QuantizationKind, QuantizedVector};

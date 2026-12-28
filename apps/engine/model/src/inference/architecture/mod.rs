//! Model architectures: [ModelSpec] is what a checkpoint declares, [DecoderModel] runs one.

mod checkpoint;
mod decoder;
mod spec;

pub use decoder::{DecoderModel, HiddenVisitor, StepBatch, StepSequence};
pub use spec::{Architecture, ModelSpec, Precision};

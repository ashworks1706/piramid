//! Model runtime backends; the only place candle or tokenizers types may appear.

// everything from candle stays behind this folder. so if we ever want another library for the
// math, only the things in here change.

#[cfg(feature = "inference-candle")]
pub mod candle;
#[cfg(feature = "inference-candle")]
pub mod tokenizers;

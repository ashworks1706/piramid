//! The Qwen2 and Qwen3 dense decoders on candle, run one layer at a time with a page-pooled cache.

// the real model. one layer does two things:
// 1. attention -> every token looks at the tokens before it and takes what it needs
// 2. mlp -> every token thinks about it alone
// and both times the result is added to what was there before, not replaced. so a layer only has
// to say what should change.
//
// what is special here: tokens of different users go through together in one long row, and only
// inside attention they are split again. a word is not allowed to look at another users words.

mod attention;
mod load;
mod model;
mod pass;
mod rotary;
#[cfg(feature = "test-support")]
pub mod testing;

pub use model::QwenModel;
pub use pass::{runs, QwenPass, WriteRun};

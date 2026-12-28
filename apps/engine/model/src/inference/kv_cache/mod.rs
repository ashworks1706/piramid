//! Page bookkeeping for the attention key/value cache: which slot each token lands in.

// the kv cache is like a parking house. page = one row of 16 spots, slot = one spot, token = a
// car.
//
// every sequence has a list of its rows (the BlockTable). they dont have to be next to each
// other, row 3 and then row 8 is fine. so there are never small gaps that nobody can use.
//
// this file doesnt touch the real numbers, it only says who parks where. the backend has the
// tensors.

mod allocator;
mod layout;

pub use allocator::{BlockAllocator, BlockTable, PoolStats};
pub use layout::KvLayout;

//! How many bytes the cache of one model needs.

/// Shape of the cache for one model, used to size the page pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvLayout {
    /// Decoder layers, each holding a key and a value store.
    pub layers: usize,
    /// Key/value heads per layer.
    pub kv_heads: usize,
    /// Width of one head.
    pub head_dim: usize,
    /// Bytes per stored element.
    pub bytes_per_element: usize,
}

impl KvLayout {
    // 2 (key and value) * layers * heads * head width * bytes. example: 24 layers, 2 heads, 64
    // wide, 2 bytes -> 12288, so 12 KB for every single token. a chat with 4000 tokens is about
    // 47 MB.
    /// Bytes one token occupies across every layer's keys and values, saturating at usize::MAX.
    pub fn bytes_per_token(&self) -> usize {
        self.checked_bytes_per_token().unwrap_or(usize::MAX)
    }

    fn checked_bytes_per_token(&self) -> Option<usize> {
        [
            self.layers,
            self.kv_heads,
            self.head_dim,
            self.bytes_per_element,
        ]
        .into_iter()
        .try_fold(2usize, usize::checked_mul)
    }

    /// Whole pages of block_size tokens that fit in budget_bytes.
    pub fn blocks_within(&self, budget_bytes: u64, block_size: usize) -> usize {
        let Some(per_block) = self
            .checked_bytes_per_token()
            .and_then(|bytes| bytes.checked_mul(block_size))
            .and_then(|bytes| u64::try_from(bytes).ok())
        else {
            return 0;
        };
        if per_block == 0 {
            return 0;
        }
        usize::try_from(budget_bytes / per_block).unwrap_or(usize::MAX)
    }
}

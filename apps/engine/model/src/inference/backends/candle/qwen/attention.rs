//! Attention over the paged key/value cache.

use candle_core::{Module, Tensor};

use super::model::Layer;
use super::pass::SequencePass;
use super::{QwenModel, QwenPass};

impl QwenModel {
    // q = what am i looking for? k = what do i have? v = what do i give you if we match?
    //
    // steps:
    // 1. make q, k, v from every token
    // 2. turn q and k by their position (rope), so the model knows who comes before whom
    // 3. write the new k and v in the cache
    // 4. read all k and v of this sequence, old and new
    // 5. q * k = how well do we match -> softmax -> mix the v with it
    /// What every token of the pass takes from the tokens it can look at, in one layer.
    pub(super) fn attention(
        &self,
        layer: usize,
        normed: &Tensor,
        pass: &QwenPass,
    ) -> candle_core::Result<Tensor> {
        let weights = &self.layers[layer];
        let queries = weights.q_proj.forward(normed)?;
        let keys = weights.k_proj.forward(normed)?;
        let values = weights.v_proj.forward(normed)?;

        let mut outputs = Vec::with_capacity(pass.sequences.len());
        for sequence in &pass.sequences {
            let (query, key) = self.rotated_query_key(weights, sequence, &queries, &keys)?;
            let value = self.split_heads(&values, sequence, self.spec.kv_heads)?;
            // write first and read after. so a new token finds itself in the cache too, like any
            // other.
            self.write_cache(layer, sequence, &key, &value)?;
            let context_keys = self.read_cache(&self.keys[layer], sequence)?;
            let context_values = self.read_cache(&self.values[layer], sequence)?;
            outputs.push(self.mix(sequence, &query, &context_keys, &context_values)?);
        }
        let joined = Tensor::cat(&outputs, 1)?;
        weights.o_proj.forward(&joined)
    }

    /// The rows of one sequence, shaped as (1, tokens, heads, head_dim).
    fn split_heads(
        &self,
        rows: &Tensor,
        sequence: &SequencePass,
        heads: usize,
    ) -> candle_core::Result<Tensor> {
        rows.narrow(1, sequence.offset, sequence.len)?.reshape((
            1,
            sequence.len,
            heads,
            self.spec.head_dim,
        ))
    }

    /// The query, heads first, and the key, tokens first, both turned by their positions.
    fn rotated_query_key(
        &self,
        weights: &Layer,
        sequence: &SequencePass,
        queries: &Tensor,
        keys: &Tensor,
    ) -> candle_core::Result<(Tensor, Tensor)> {
        let mut query = self
            .split_heads(queries, sequence, self.spec.attention_heads)?
            .transpose(1, 2)?
            .contiguous()?;
        let mut key = self.split_heads(keys, sequence, self.spec.kv_heads)?;
        if let (Some(q_norm), Some(k_norm)) = (&weights.q_norm, &weights.k_norm) {
            // only qwen3 has this. it brings q and k to a normal size first, so the scores cant
            // explode.
            query = q_norm.forward(&query)?;
            key = k_norm.forward(&key)?;
        }
        // before the cache, so the position is already inside the saved keys and we never have to
        // do it again for old tokens.
        let query = candle_nn::rotary_emb::rope(&query, &sequence.cos, &sequence.sin)?;
        let key = candle_nn::rotary_emb::rope_thd(&key, &sequence.cos, &sequence.sin)?;
        Ok((query, key))
    }

    /// Write the new keys and values of a sequence into its cache slots.
    fn write_cache(
        &self,
        layer: usize,
        sequence: &SequencePass,
        key: &Tensor,
        value: &Tensor,
    ) -> candle_core::Result<()> {
        let key_rows = key.squeeze(0)?.to_dtype(self.kv_dtype)?;
        let value_rows = value.squeeze(0)?.to_dtype(self.kv_dtype)?.contiguous()?;
        for run in &sequence.write_runs {
            let new_keys = key_rows.narrow(0, run.token, run.len)?;
            let new_values = value_rows.narrow(0, run.token, run.len)?;
            self.keys[layer].slice_set(&new_keys, 0, run.slot)?;
            self.values[layer].slice_set(&new_values, 0, run.slot)?;
        }
        Ok(())
    }

    /// Every cached key or value a sequence can look at, shaped as (1, query heads, tokens, head_dim).
    fn read_cache(&self, store: &Tensor, sequence: &SequencePass) -> candle_core::Result<Tensor> {
        let spec = &self.spec;
        let rows = store
            // the pages are all over the place, like 3, 8, 1. this picks them in the right order.
            .index_select(&sequence.context, 0)?
            .to_dtype(self.dtype)?;
        let context = rows.dim(0)?;
        let heads = rows.transpose(0, 1)?.unsqueeze(0)?;
        // how many query heads share one key/value head. 14 / 2 = 7.
        let sharing = spec.attention_heads / spec.kv_heads;
        if sharing == 1 {
            return heads.contiguous();
        }
        heads
            .unsqueeze(2)?
            // 2 kv heads have to look like 14, so everyone is repeated 7 times.
            .expand((1, spec.kv_heads, sharing, context, spec.head_dim))?
            .reshape((1, spec.attention_heads, context, spec.head_dim))
    }

    /// Score the query against the keys, and mix the values by those scores.
    fn mix(
        &self,
        sequence: &SequencePass,
        query: &Tensor,
        keys: &Tensor,
        values: &Tensor,
    ) -> candle_core::Result<Tensor> {
        let width = self.spec.attention_heads * self.spec.head_dim;
        // without this the scores get bigger the wider the head is, and then softmax gives 100%
        // to one token and nothing to the rest.
        let scale = 1.0 / (self.spec.head_dim as f64).sqrt();
        let mut scores = (query.matmul(&keys.t()?)? * scale)?;
        if let Some(mask) = &sequence.mask {
            scores = scores.broadcast_add(mask)?;
        }
        let probabilities = candle_nn::ops::softmax_last_dim(&scores)?;
        probabilities
            .matmul(values)?
            .transpose(1, 2)?
            .reshape((1, sequence.len, width))
    }
}

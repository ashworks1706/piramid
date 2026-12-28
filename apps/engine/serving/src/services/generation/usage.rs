//! Token counts and timings in the two forms the API answers in.

use piramid_model::inference::batching::Usage;

use crate::services::api::{GenerationUsageDto, OpenAiUsage};
use crate::services::duration::timing_ms;

/// Usage in native API form.
pub fn usage_to_response(usage: &Usage) -> GenerationUsageDto {
    GenerationUsageDto {
        prompt_tokens: usage.prompt_tokens,
        cached_prompt_tokens: usage.cached_prompt_tokens,
        completion_tokens: usage.completion_tokens,
        time_to_first_token_ms: usage.time_to_first_token.map(timing_ms),
        total_ms: timing_ms(usage.total_time),
    }
}

/// Usage in OpenAI form.
pub fn usage_to_openai(usage: &Usage) -> OpenAiUsage {
    OpenAiUsage {
        prompt_tokens: usage.prompt_tokens,
        completion_tokens: usage.completion_tokens,
        total_tokens: usage.prompt_tokens.saturating_add(usage.completion_tokens),
    }
}

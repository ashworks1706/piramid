//! Answering one question under one arm, with every step timed.

use std::time::{Duration, Instant};

use piramid_core::config::SamplingConfig;
use piramid_model::embeddings::Embedder;
use piramid_model::inference::batching::{GenerationEvent, Usage};
use piramid_model::inference::tokenizer::ChatMessage;
use piramid_model::inference::InferenceManager;
use piramid_serving::services::generation::insert_passages;

use super::dataset::Question;
use super::failure::{Context, Failure};
use super::plan::Arm;
use super::report::{millis, Record};
use super::retrieval::Source;
use super::scoring;

/// System message every arm starts from.
const INSTRUCTION: &str = "Answer the question with a short phrase.";

/// What every arm shares: the same model, the same embedder, the same settings.
pub struct Answerer<'a> {
    /// The loaded model.
    pub model: &'a InferenceManager,
    /// What turns a question into a vector.
    pub embedder: &'a dyn Embedder,
    /// How tokens are chosen.
    pub sampling: SamplingConfig,
    /// Passages retrieved per question.
    pub k: usize,
}

/// What the model wrote, and when.
struct Output {
    text: String,
    /// From the question to the first token.
    first_token: Option<Duration>,
    usage: Usage,
}

impl Answerer<'_> {
    /// Asks one question, with passages from source when the arm has one.
    pub async fn answer(
        &self,
        arm: Arm,
        source: Option<&Source>,
        question: &Question,
    ) -> Result<Record, Failure> {
        let started = Instant::now();
        let mut messages = vec![
            chat_message("system", INSTRUCTION),
            chat_message("user", &question.question),
        ];
        let retrieved = match source {
            Some(source) => Some(
                source
                    .retrieve(self.embedder, &question.question, self.k)
                    .await?,
            ),
            None => None,
        };
        let retrieval_ms = retrieved.as_ref().map(|_| millis(started.elapsed()));
        if let Some(retrieved) = &retrieved {
            insert_passages(&mut messages, &retrieved.passages);
        }
        let output = self.generate(&messages, started).await.map_err(|reason| {
            Failure(format!(
                "question {} under {}: {}",
                question.id,
                arm.as_str(),
                reason.0
            ))
        })?;

        let retrieved = retrieved.as_ref();
        let usage = &output.usage;
        let gold_ids = question.gold_ids();
        Ok(Record {
            question: question.id.clone(),
            arm: arm.as_str(),
            embed_ms: retrieved.and_then(|retrieved| retrieved.embed_ms),
            search_ms: retrieved.and_then(|retrieved| retrieved.search_ms),
            fetch_ms: retrieved.and_then(|retrieved| retrieved.fetch_ms),
            retrieval_ms,
            prefill_ms: usage.time_to_first_token.map(millis),
            ttft_ms: output.first_token.map(millis),
            decode_tokens_per_sec: scoring::decode_tokens_per_second(
                usage.completion_tokens,
                usage.time_to_first_token,
                usage.total_time,
            ),
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            recall: retrieved
                .and_then(|retrieved| scoring::recall_at_k(&retrieved.passage_ids, &gold_ids)),
            exact_match: scoring::exact_match(&output.text, &question.answers),
            output: output.text,
        })
    }

    /// Runs one generation to its end. The first token is timed from started.
    async fn generate(
        &self,
        messages: &[ChatMessage],
        started: Instant,
    ) -> Result<Output, Failure> {
        let prompt = self
            .model
            .render_chat(messages)
            .context("render the prompt")?;
        let tokens = self
            .model
            .tokenize(&prompt)
            .context("tokenize the prompt")?;
        let mut generation = self
            .model
            .generate(tokens, self.sampling.clone())
            .await
            .context("queue the generation")?;

        let mut text = String::new();
        let mut first_token = None;
        loop {
            match generation.next().await {
                Some(GenerationEvent::Token { text: piece, .. }) => {
                    first_token.get_or_insert_with(|| started.elapsed());
                    text.push_str(&piece);
                }
                Some(GenerationEvent::Finished { usage, .. }) => {
                    return Ok(Output {
                        text,
                        first_token,
                        usage,
                    })
                }
                Some(GenerationEvent::Failed(error)) => {
                    return Err(Failure(format!("generate: {error}")))
                }
                None => return Err(Failure("the engine ended without a result".to_string())),
            }
        }
    }
}

fn chat_message(role: &str, content: &str) -> ChatMessage {
    ChatMessage {
        role: role.to_string(),
        content: content.to_string(),
    }
}

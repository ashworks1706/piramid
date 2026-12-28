//! The engine thread: plans steps, runs the driver, samples, streams tokens, finishes sequences.

// one thread owns the model, and everybody else sends it letters. why? there is only one gpu and
// one cache. with many threads we would need locks everywhere, and like this there is simply
// nobody to fight with.
//
// one round of the loop:
// 1. new letters? take them in
// 2. ask the scheduler who is on the bus
// 3. run the model once
// 4. pick a token for everyone who is ready, send it out
// 5. again

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use piramid_core::config::SamplingConfig;
use piramid_core::error::InferenceError;
use piramid_core::stats::{EngineGauges, InferenceMetrics};
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc, oneshot};

use crate::inference::architecture::DecoderModel;
use crate::inference::batching::request::{FinishReason, GenerationEvent, Usage};
use crate::inference::batching::scheduler::{PlannedEntry, PlannedStep, Scheduler, Sequence};
use crate::inference::batching::stop::{StopMatcher, StopOutcome};
use crate::inference::forward::{Driver, SequenceProgress};
use crate::inference::sampling::Sampler;
use crate::inference::tokenizer::{TextStream, Tokenizer};

/// A request for the engine thread.
#[derive(Debug)]
pub enum Command {
    /// Queue a generation; the reply carries its id or why it was refused.
    Submit {
        /// Prompt token ids.
        prompt: Vec<u32>,
        /// Sampling settings, including max_new_tokens and stop strings.
        sampling: SamplingConfig,
        /// Where events go.
        events: mpsc::UnboundedSender<GenerationEvent>,
        /// Admission result.
        reply: oneshot::Sender<Result<u64, InferenceError>>,
    },
    /// Fail every queued and running generation and stop the thread.
    Shutdown,
}

/// Per-sequence state the worker keeps beside the scheduler's.
#[derive(Debug)]
pub struct Caller {
    sampler: Sampler,
    text: TextStream,
    stops: StopMatcher,
    events: mpsc::UnboundedSender<GenerationEvent>,
    first_token: Option<Duration>,
}

/// What the worker needs besides the driver and scheduler.
pub struct WorkerContext {
    /// Converts sampled tokens to text.
    pub tokenizer: Arc<dyn Tokenizer>,
    /// Token ids that end a generation.
    pub eos_token_ids: HashSet<u32>,
    /// Where counters go.
    pub metrics: Arc<InferenceMetrics>,
    /// Generated tokens per chunk, for the chunk boundary hook point.
    pub chunk_tokens: usize,
    /// Longest prompt plus completion.
    pub max_sequence_length: usize,
}

impl std::fmt::Debug for WorkerContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerContext")
            .field("eos_token_ids", &self.eos_token_ids)
            .field("chunk_tokens", &self.chunk_tokens)
            .finish_non_exhaustive()
    }
}

impl Caller {
    // nobody is listening anymore? thats fine, cancel_abandoned throws the sequence out on the
    // next round.
    /// Send an event to whoever asked for the generation.
    fn send(&self, event: GenerationEvent) {
        let _ = self.events.send(event);
    }
}

/// Run the engine loop until a shutdown command or until every sender is dropped.
pub fn run<M: DecoderModel>(
    driver: Driver<M>,
    scheduler: Scheduler<Caller>,
    context: WorkerContext,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let mut worker = Worker {
        driver,
        scheduler,
        context,
        next_id: 1,
    };
    loop {
        match next_action(&mut commands, worker.scheduler.is_idle()) {
            // first empty the whole mailbox, then drive. so 5 requests that came at the same
            // moment go in the same step.
            Action::Handle(Command::Submit {
                prompt,
                sampling,
                events,
                reply,
            }) => {
                let admitted = worker.admit(prompt, &sampling, events);
                let _ = reply.send(admitted);
            }
            Action::Handle(Command::Shutdown) | Action::Stop => break,
            Action::Step => worker.step(),
        }
    }
    worker.stop();
}

/// What one round of the loop does.
enum Action {
    /// Act on a command.
    Handle(Command),
    /// No command is waiting: run a forward step.
    Step,
    /// Every sender is gone.
    Stop,
}

// nothing to do -> sleep until a letter comes. something to do -> only look quickly in the
// mailbox and keep driving.
fn next_action(commands: &mut mpsc::UnboundedReceiver<Command>, is_idle: bool) -> Action {
    if is_idle {
        return commands
            .blocking_recv()
            .map_or(Action::Stop, Action::Handle);
    }
    match commands.try_recv() {
        Ok(command) => Action::Handle(command),
        Err(TryRecvError::Empty) => Action::Step,
        Err(TryRecvError::Disconnected) => Action::Stop,
    }
}

/// Everything the engine thread owns.
struct Worker<M: DecoderModel> {
    driver: Driver<M>,
    scheduler: Scheduler<Caller>,
    context: WorkerContext,
    next_id: u64,
}

impl<M: DecoderModel> Worker<M> {
    // sampler first, because it checks the settings. bad temperature -> say no before it takes a
    // place in the queue.
    /// Queue a generation and return its id, or why it was refused.
    fn admit(
        &mut self,
        prompt: Vec<u32>,
        sampling: &SamplingConfig,
        events: mpsc::UnboundedSender<GenerationEvent>,
    ) -> Result<u64, InferenceError> {
        let id = self.next_id;
        self.next_id += 1;

        let caller = Caller {
            sampler: Sampler::new(sampling)?,
            text: TextStream::new(),
            stops: StopMatcher::new(&sampling.stop),
            events,
            first_token: None,
        };
        let prompt_tokens = prompt.len() as u64;
        let sequence = Sequence::new(id, prompt, sampling.max_new_tokens, caller);
        self.scheduler.submit(sequence)?;
        self.context.metrics.record_admitted(prompt_tokens);
        Ok(id)
    }

    /// One round: plan who computes what, run the model, sample a token for everyone ready.
    fn step(&mut self) {
        self.fail_expired();
        self.cancel_abandoned();

        let mut step = self.scheduler.plan();
        for _ in &step.preempted {
            self.context.metrics.record_preemption();
        }
        let planning_failures = std::mem::take(&mut step.failed);
        // an empty step can mean two things. some failed while planning -> just try again next
        // round, there is room now. nobody failed but nobody fits either -> without giving up on
        // one, this loop spins forever and does nothing.
        if step.is_empty() && planning_failures.is_empty() {
            self.fail_first_sequence();
        }
        for (sequence, error) in planning_failures {
            tracing::error!(target: "piramid::inference", %error, id = sequence.id, "planning a sequence failed");
            self.fail(&sequence, error);
        }
        if !step.is_empty() {
            match self.run_model(&step) {
                Ok(logits) => self.sample_step(&step, logits),
                Err(error) => self.fail_step(&step, &error),
            }
        }
        self.publish_gauges();
    }

    /// Fail everything still queued or running.
    fn stop(&mut self) {
        let error = InferenceError::Stopped("the inference engine is shutting down".to_string());
        for sequence in self.scheduler.drain() {
            self.fail(&sequence, error.clone());
        }
        self.publish_gauges();
    }

    /// Fail the sequences that waited longer than the queue timeout.
    fn fail_expired(&mut self) {
        for sequence in self.scheduler.expire(Instant::now()) {
            let message = "waited longer than queue_timeout_ms for admission";
            self.fail(&sequence, InferenceError::Timeout(message.to_string()));
        }
    }

    // user closed the tab? then nobody reads the text, so stop writing it.
    fn cancel_abandoned(&mut self) {
        self.scheduler
            .remove_where(|sequence| sequence.payload.events.is_closed());
    }

    /// Give up on the first sequence, because the cache cannot hold it.
    fn fail_first_sequence(&mut self) {
        let Some(id) = self.scheduler.ids().first().copied() else {
            return;
        };
        let message = "the key/value cache cannot hold this sequence";
        self.remove_and_fail(id, InferenceError::Runtime(message.to_string()));
    }

    /// Run the planned step, record how long it took, and return the logits in batch order.
    fn run_model(&mut self, step: &PlannedStep<Caller>) -> Result<Vec<Vec<f32>>, InferenceError> {
        let started = Instant::now();
        let chunk_tokens = self.context.chunk_tokens.max(1);
        let progress = step_progress(&self.scheduler, &step.entries, chunk_tokens)?;
        let logits = self.driver.step(&step.batch, &progress)?;

        // one token and not the first time -> its writing. everything else was reading a prompt.
        let is_decode = |entry: &&PlannedEntry| entry.tokens == 1 && !entry.first_step;
        let decode_tokens = step.entries.iter().filter(is_decode).count() as u64;
        let prefill_tokens = step.batch.tokens() as u64 - decode_tokens;
        self.context.metrics.record_step(
            step.entries.len() as u64,
            prefill_tokens,
            decode_tokens,
            started.elapsed(),
        );
        Ok(logits)
    }

    // they were all in the same step, so we dont know whose fault it was. all of them fail, but
    // the engine keeps running for the next ones.
    fn fail_step(&mut self, step: &PlannedStep<Caller>, error: &InferenceError) {
        tracing::error!(target: "piramid::inference", %error, "forward step failed");
        for entry in &step.entries {
            self.remove_and_fail(entry.id, error.clone());
        }
    }

    /// Sample one token for every sequence that got logits, and finish or fail those that end.
    fn sample_step(&mut self, step: &PlannedStep<Caller>, logits: Vec<Vec<f32>>) {
        let mut rows = logits.into_iter();
        for entry in step.entries.iter().filter(|entry| entry.samples) {
            let sampled = match rows.next() {
                Some(mut row) => self.sample(entry.id, &mut row),
                None => Err(InferenceError::Runtime(
                    "the forward step returned no logits for this sequence".to_string(),
                )),
            };
            match sampled {
                Ok(None) => {}
                Ok(Some(reason)) => self.finish(entry.id, reason),
                Err(error) => self.remove_and_fail(entry.id, error),
            }
        }
    }

    // three ways to end: the model says "im done" (eos), a stop word shows up, or the limit is
    // reached.
    /// Sample the next token of a sequence and stream it. Returns a finish reason when it ends.
    fn sample(
        &mut self,
        id: u64,
        logits: &mut [f32],
    ) -> Result<Option<FinishReason>, InferenceError> {
        let Some(sequence) = self.scheduler.running_mut(id) else {
            return Ok(None);
        };
        let token = sequence.payload.sampler.sample(logits, &sequence.tokens)?;
        self.context.metrics.record_generated();
        record_first_token(sequence, &self.context.metrics);
        sequence.tokens.push(token);

        // the eos token itself is never shown. but maybe we were still holding back some text for
        // a stop word that never came, so let that out now.
        if self.context.eos_token_ids.contains(&token) {
            let text = sequence.payload.stops.flush();
            if !text.is_empty() {
                sequence
                    .payload
                    .send(GenerationEvent::Token { token, text });
            }
            return Ok(Some(FinishReason::Stop));
        }

        let tokenizer = self.context.tokenizer.as_ref();
        let delta = sequence.payload.text.push(tokenizer, token)?;
        let StopOutcome { mut text, stopped } = sequence.payload.stops.push(&delta);
        if stopped {
            sequence
                .payload
                .send(GenerationEvent::Token { token, text });
            return Ok(Some(FinishReason::Stop));
        }

        let is_at_limit = sequence.generated() >= sequence.max_new_tokens
            || sequence.tokens.len() >= self.context.max_sequence_length;
        if is_at_limit {
            text.push_str(&sequence.payload.stops.flush());
        }
        sequence
            .payload
            .send(GenerationEvent::Token { token, text });
        Ok(is_at_limit.then_some(FinishReason::Length))
    }

    /// End a generation normally and tell its caller.
    fn finish(&mut self, id: u64, reason: FinishReason) {
        let Some(sequence) = self.scheduler.remove(id) else {
            return;
        };
        self.context.metrics.record_finished();
        let usage = usage(&sequence);
        sequence
            .payload
            .send(GenerationEvent::Finished { reason, usage });
    }

    /// Take a sequence out of the scheduler and tell its caller why.
    fn remove_and_fail(&mut self, id: u64, error: InferenceError) {
        if let Some(sequence) = self.scheduler.remove(id) {
            self.fail(&sequence, error);
        }
    }

    /// Tell the caller of a sequence, already out of the scheduler, why it ended.
    fn fail(&self, sequence: &Sequence<Caller>, error: InferenceError) {
        self.context.metrics.record_failed();
        sequence.payload.send(GenerationEvent::Failed(error));
    }

    fn publish_gauges(&self) {
        let pool = self.scheduler.pool();
        self.context.metrics.set_gauges(EngineGauges {
            queue_depth: self.scheduler.waiting() as u64,
            running: self.scheduler.running_count() as u64,
            kv_blocks_total: pool.total_blocks as u64,
            kv_blocks_used: pool.used_blocks as u64,
            kv_blocks_cached: pool.cached_blocks as u64,
            kv_evictions: pool.evictions,
            prefix_hit_tokens: pool.prefix_hit_tokens,
            prefix_lookup_tokens: pool.prefix_lookup_tokens,
        });
    }
}

/// Where each planned sequence stands. Errors when a planned sequence is not running.
pub fn step_progress<'s>(
    scheduler: &'s Scheduler<Caller>,
    entries: &[PlannedEntry],
    chunk_tokens: usize,
) -> Result<Vec<SequenceProgress<'s>>, InferenceError> {
    entries
        .iter()
        .map(|entry| {
            let sequence = scheduler.running(entry.id).ok_or_else(|| {
                InferenceError::Runtime(format!("planned sequence {} is not running", entry.id))
            })?;
            let generated = sequence.generated();
            Ok(SequenceProgress {
                tokens: sequence.tokens.as_slice(),
                first_step: entry.first_step,
                finished_chunk: (entry.samples
                    && generated > 0
                    && generated.is_multiple_of(chunk_tokens))
                .then(|| generated / chunk_tokens - 1),
            })
        })
        .collect()
}

/// Note how long the first token of a sequence took. Later tokens change nothing.
fn record_first_token(sequence: &mut Sequence<Caller>, metrics: &InferenceMetrics) {
    if sequence.payload.first_token.is_some() {
        return;
    }
    let waited = sequence.arrived.elapsed();
    sequence.payload.first_token = Some(waited);
    metrics.record_first_token(waited);
    metrics.record_cached_prompt(sequence.cached_prompt_tokens as u64);
}

fn usage(sequence: &Sequence<Caller>) -> Usage {
    Usage {
        prompt_tokens: sequence.prompt_len,
        cached_prompt_tokens: sequence.cached_prompt_tokens,
        completion_tokens: sequence.generated(),
        time_to_first_token: sequence.payload.first_token,
        total_time: sequence.arrived.elapsed(),
    }
}

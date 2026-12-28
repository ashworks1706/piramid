//! Loads a model from configuration, runs its engine thread, and hands out streamed generations.

// the front desk of the engine. outside is async code with many requests, inside is one normal
// thread that does math. between them only channels.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use piramid_core::config::{HardwareConfig, InferenceConfig, SamplingConfig};
use piramid_core::error::InferenceError;
use piramid_core::stats::InferenceMetrics;
use tokio::sync::{mpsc, oneshot};

use crate::fusion::RetrievalHook;
use crate::inference::architecture::{Architecture, ModelSpec};
use crate::inference::batching::request::{FinishReason, GenerationEvent, Usage};
use crate::inference::batching::worker::Command;
use crate::inference::tokenizer::{ChatMessage, ChatTemplate, Tokenizer};
use piramid_hardware::gpu::{GpuManager, Reservation};

/// A loaded model, its tokenizer and the thread that runs it.
pub struct InferenceManager {
    model_name: String,
    architecture: Architecture,
    device: String,
    tokenizer: Arc<dyn Tokenizer>,
    template: ChatTemplate,
    defaults: SamplingConfig,
    max_sequence_length: usize,
    hook_name: &'static str,
    metrics: Arc<InferenceMetrics>,
    commands: mpsc::UnboundedSender<Command>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    reservations: Vec<Reservation>,
}

impl std::fmt::Debug for InferenceManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InferenceManager")
            .field("model_name", &self.model_name)
            .field("architecture", &self.architecture)
            .field("device", &self.device)
            .field("hook", &self.hook_name)
            .finish_non_exhaustive()
    }
}

/// A generation in flight: its events arrive in order and end with Finished or Failed.
#[derive(Debug)]
pub struct Generation {
    /// Identifier within the engine.
    pub id: u64,
    /// Tokens in the prompt.
    pub prompt_tokens: usize,
    events: mpsc::UnboundedReceiver<GenerationEvent>,
}

/// A generation read to its end.
#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    /// The generated text.
    pub text: String,
    /// The generated token ids.
    pub tokens: Vec<u32>,
    /// Why it ended.
    pub reason: FinishReason,
    /// Counts and timings.
    pub usage: Usage,
}

impl Generation {
    /// The next event, or None once the stream has ended.
    pub async fn next(&mut self) -> Option<GenerationEvent> {
        self.events.recv().await
    }

    /// Read every event and return the whole completion.
    pub async fn collect(mut self) -> Result<Completion, InferenceError> {
        let mut text = String::new();
        let mut tokens = Vec::new();
        while let Some(event) = self.events.recv().await {
            match event {
                GenerationEvent::Token { token, text: delta } => {
                    tokens.push(token);
                    text.push_str(&delta);
                }
                GenerationEvent::Finished { reason, usage } => {
                    return Ok(Completion {
                        text,
                        tokens,
                        reason,
                        usage,
                    })
                }
                GenerationEvent::Failed(error) => return Err(error),
            }
        }
        Err(InferenceError::Stopped(
            "the engine ended the generation without a result".to_string(),
        ))
    }
}

/// What a caller needs to know about the loaded model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// Name clients address the model by.
    pub name: String,
    /// Decoder family.
    pub architecture: &'static str,
    /// Device the model runs on.
    pub device: String,
    /// Longest prompt plus completion.
    pub max_sequence_length: usize,
    /// The retrieval hook the forward pass consults.
    pub hook: &'static str,
}

impl InferenceManager {
    // the order here: read the small json files first, check everything, and only then load the
    // many gigabytes. so a wrong setting fails in a second and not after two minutes.
    /// Load the model configuration names and start its engine thread.
    pub fn load(
        config: &InferenceConfig,
        hardware: &HardwareConfig,
        _gpu: Option<&GpuManager>,
        hook: Arc<dyn RetrievalHook>,
    ) -> Result<Self, InferenceError> {
        config.validate().map_err(InferenceError::Load)?;
        let dir = checkpoint_dir(config)?;
        let spec = ModelSpec::from_dir(&dir)?;
        if let Some(named) = &config.architecture {
            if Architecture::parse(named)? != spec.architecture {
                return Err(InferenceError::Load(format!(
                    "runtime.inference.architecture is {named} but the checkpoint is {}",
                    spec.architecture.as_str()
                )));
            }
        }
        let tokenizer_dir = tokenizer_dir(config, &dir)?;
        let template = ChatTemplate::from_dir(&tokenizer_dir)?;
        let device = config.resolved_device(hardware);
        let model_name = config.model_name.clone().unwrap_or_else(|| {
            dir.file_name().map_or_else(
                || dir.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        });
        let hook_name = hook.name();
        let loaded = start()?;
        tracing::info!(
            target: "piramid::inference",
            model = %model_name,
            device = %device,
            kv_blocks = loaded.kv_blocks,
            "model loaded"
        );
        Ok(Self {
            model_name,
            architecture: loaded.architecture,
            device,
            tokenizer: loaded.tokenizer,
            template,
            defaults: config.sampling.clone(),
            max_sequence_length: config.max_sequence_length,
            hook_name,
            metrics: loaded.metrics,
            commands: loaded.commands,
            thread: Mutex::new(Some(loaded.thread)),
            reservations: loaded.reservations,
        })
    }

    /// What is loaded and where.
    pub fn info(&self) -> ModelInfo {
        ModelInfo {
            name: self.model_name.clone(),
            architecture: self.architecture.as_str(),
            device: self.device.clone(),
            max_sequence_length: self.max_sequence_length,
            hook: self.hook_name,
        }
    }

    /// Sampling settings a request starts from.
    pub fn defaults(&self) -> &SamplingConfig {
        &self.defaults
    }

    /// Render a conversation through the checkpoint's chat template.
    pub fn render_chat(&self, messages: &[ChatMessage]) -> Result<String, InferenceError> {
        self.template.render(messages)
    }

    /// Token ids of prompt text.
    pub fn tokenize(&self, text: &str) -> Result<Vec<u32>, InferenceError> {
        self.tokenizer.encode(text)
    }

    /// Queue a generation. Returns once the engine has admitted or refused it.
    pub async fn generate(
        &self,
        prompt: Vec<u32>,
        sampling: SamplingConfig,
    ) -> Result<Generation, InferenceError> {
        let prompt_tokens = prompt.len();
        let (events, receiver) = mpsc::unbounded_channel();
        let (reply, admitted) = oneshot::channel();
        self.commands
            .send(Command::Submit {
                prompt,
                sampling,
                events,
                reply,
            })
            .map_err(|_| InferenceError::Stopped("the inference engine has stopped".to_string()))?;
        let id = admitted.await.map_err(|_| {
            InferenceError::Stopped("the inference engine has stopped".to_string())
            // two question marks, two different problems. first: the thread is dead and never
            // answered. second: it answered, and the answer is no.
        })??;
        Ok(Generation {
            id,
            prompt_tokens,
            events: receiver,
        })
    }

    /// Device memory bytes held for the weights and the key/value cache.
    pub fn reserved_device_bytes(&self) -> u64 {
        self.reservations.iter().map(Reservation::bytes).sum()
    }

    /// Counters and gauges of the engine.
    pub fn metrics(&self) -> &InferenceMetrics {
        &self.metrics
    }

    /// Fail every queued and running generation and wait for the engine thread to exit.
    pub fn shutdown(&self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.lock().take() {
            if thread.join().is_err() {
                tracing::error!(target: "piramid::inference", "inference engine thread panicked");
            }
        }
    }
}

// if the manager goes away, the thread has to go too. otherwise it would sit there forever with
// the gpu memory in its hands.
impl Drop for InferenceManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn checkpoint_dir(config: &InferenceConfig) -> Result<PathBuf, InferenceError> {
    let path = config.model_path.as_deref().ok_or_else(|| {
        InferenceError::Load("runtime.inference.model_path is required".to_string())
    })?;
    let dir = Path::new(path);
    if !dir.is_dir() {
        return Err(InferenceError::Load(format!(
            "runtime.inference.model_path {path} is not a directory"
        )));
    }
    Ok(dir.to_path_buf())
}

/// The directory tokenizer.json and tokenizer_config.json are read from.
fn tokenizer_dir(config: &InferenceConfig, checkpoint: &Path) -> Result<PathBuf, InferenceError> {
    let Some(path) = config.tokenizer_path.as_deref() else {
        return Ok(checkpoint.to_path_buf());
    };
    let dir = Path::new(path);
    if !dir.is_dir() {
        return Err(InferenceError::Load(format!(
            "runtime.inference.tokenizer_path {path} is not a directory"
        )));
    }
    Ok(dir.to_path_buf())
}

struct Started {
    architecture: Architecture,
    tokenizer: Arc<dyn Tokenizer>,
    metrics: Arc<InferenceMetrics>,
    commands: mpsc::UnboundedSender<Command>,
    thread: std::thread::JoinHandle<()>,
    kv_blocks: usize,
    reservations: Vec<Reservation>,
}

fn start() -> Result<Started, InferenceError> {
    Err(InferenceError::Unavailable(
        "no decoder backend is implemented yet".to_string(),
    ))
}

/// The token ids that end a generation: the checkpoint's plus the chat template's eos_token.
pub fn eos_set(
    checkpoint: &[u32],
    eos_text: Option<&str>,
    tokenizer: &dyn Tokenizer,
) -> Result<std::collections::HashSet<u32>, InferenceError> {
    let mut ids: std::collections::HashSet<u32> = checkpoint.iter().copied().collect();
    if let Some(text) = eos_text {
        let id = tokenizer.token_id(text).ok_or_else(|| {
            InferenceError::Load(format!(
                "tokenizer_config.json eos_token {text} is not in the tokenizer vocabulary"
            ))
        })?;
        ids.insert(id);
    }
    if ids.is_empty() {
        return Err(InferenceError::Load(
            "the checkpoint names no end-of-sequence token".to_string(),
        ));
    }
    Ok(ids)
}

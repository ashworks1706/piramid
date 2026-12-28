//! Loads a model from configuration, runs its engine thread, and hands out streamed generations.

// the front desk of the engine. outside is async code with many requests, inside is one normal
// thread that does math. between them only channels.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use piramid_core::config::{HardwareConfig, InferenceConfig, SamplingConfig};
use piramid_core::error::InferenceError;
use piramid_core::stats::InferenceMetrics;
use piramid_hardware::gpu::{GpuManager, Reservation};
use tokio::sync::{mpsc, oneshot};

use crate::fusion::RetrievalHook;
use crate::inference::architecture::{Architecture, ModelSpec};
use crate::inference::batching::worker::Command;
use crate::inference::generation::Generation;
use crate::inference::startup::{self, EngineSetup};
use crate::inference::tokenizer::{ChatMessage, ChatTemplate, Tokenizer};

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
        gpu: Option<&GpuManager>,
        hook: Arc<dyn RetrievalHook>,
    ) -> Result<Self, InferenceError> {
        config.validate().map_err(InferenceError::Load)?;
        let dir = checkpoint_dir(config)?;
        let spec = ModelSpec::from_dir(&dir)?;
        ensure_architecture(config, &spec)?;
        let architecture = spec.architecture;
        let tokenizer_dir = tokenizer_dir(config, &dir)?;
        let template = ChatTemplate::from_dir(&tokenizer_dir)?;
        let device = config.resolved_device(hardware);
        let model_name = model_name(config, &dir);
        let hook_name = hook.name();
        let engine = startup::start(EngineSetup {
            config,
            dir: &dir,
            tokenizer_dir: &tokenizer_dir,
            spec,
            device: &device,
            gpu,
            eos_text: template.eos_text(),
            hook,
        })?;
        tracing::info!(
            target: "piramid::inference",
            model = %model_name,
            device = %device,
            kv_blocks = engine.kv_blocks,
            "model loaded"
        );
        Ok(Self {
            model_name,
            architecture,
            device,
            tokenizer: engine.tokenizer,
            template,
            defaults: config.sampling.clone(),
            max_sequence_length: config.max_sequence_length,
            hook_name,
            metrics: engine.metrics,
            commands: engine.commands,
            thread: Mutex::new(Some(engine.thread)),
            reservations: engine.reservations,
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
            .map_err(|_| stopped_error())?;
        // two question marks, two different problems. first: the thread is dead and never
        // answered. second: it answered, and the answer is no.
        let id = admitted.await.map_err(|_| stopped_error())??;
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

/// The directory the weights and config.json are read from.
fn checkpoint_dir(config: &InferenceConfig) -> Result<PathBuf, InferenceError> {
    match config.model_path.as_deref() {
        Some(path) => existing_dir("model_path", path),
        None => Err(InferenceError::Load(
            "runtime.inference.model_path is required".to_string(),
        )),
    }
}

/// The directory tokenizer.json and tokenizer_config.json are read from.
fn tokenizer_dir(config: &InferenceConfig, checkpoint: &Path) -> Result<PathBuf, InferenceError> {
    match config.tokenizer_path.as_deref() {
        Some(path) => existing_dir("tokenizer_path", path),
        None => Ok(checkpoint.to_path_buf()),
    }
}

/// The path of a runtime.inference setting, once it is known to be a directory.
fn existing_dir(setting: &str, path: &str) -> Result<PathBuf, InferenceError> {
    let dir = PathBuf::from(path);
    if !dir.is_dir() {
        return Err(InferenceError::Load(format!(
            "runtime.inference.{setting} {path} is not a directory"
        )));
    }
    Ok(dir)
}

/// The name clients address the model by: the configured one, or that of its directory.
fn model_name(config: &InferenceConfig, dir: &Path) -> String {
    if let Some(name) = &config.model_name {
        return name.clone();
    }
    match dir.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => dir.display().to_string(),
    }
}

/// Refuse a checkpoint of another architecture than the one the configuration names.
fn ensure_architecture(config: &InferenceConfig, spec: &ModelSpec) -> Result<(), InferenceError> {
    match &config.architecture {
        Some(name) if Architecture::parse(name)? != spec.architecture => {
            Err(InferenceError::Load(format!(
                "runtime.inference.architecture is {name} but the checkpoint is {}",
                spec.architecture.as_str()
            )))
        }
        _ => Ok(()),
    }
}

/// The error for a call after the engine thread has ended.
fn stopped_error() -> InferenceError {
    InferenceError::Stopped("the inference engine has stopped".to_string())
}

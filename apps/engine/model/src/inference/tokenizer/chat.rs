//! The chat template a checkpoint ships in tokenizer_config.json, rendered with minijinja.

// a chat model still only continues text. so user and assistant is just one long text with
// markers in it:
// <|im_start|>user
// hi<|im_end|>
// <|im_start|>assistant
// and then the model writes on from there. every model was trained with its own markers, so we
// take the template that came with it and never write our own.

use std::path::Path;

use minijinja::{Environment, ErrorKind};
use piramid_core::error::InferenceError;
use serde::{Deserialize, Serialize};

/// One turn of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// Who wrote the turn: system, user, assistant or tool.
    pub role: String,
    /// What the turn says.
    pub content: String,
}

/// A checkpoint's chat template and the special tokens it refers to.
#[derive(Debug)]
pub struct ChatTemplate {
    environment: Environment<'static>,
    bos_token: String,
    eos_token: Option<String>,
}

const TEMPLATE: &str = "chat";

#[derive(Debug, Deserialize)]
struct TokenizerConfig {
    chat_template: Option<TemplateField>,
    bos_token: Option<TokenField>,
    eos_token: Option<TokenField>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TemplateField {
    One(String),
    Named(Vec<NamedTemplate>),
}

#[derive(Debug, Deserialize)]
struct NamedTemplate {
    name: String,
    template: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TokenField {
    Text(String),
    Added { content: String },
}

impl TokenField {
    fn into_text(self) -> String {
        match self {
            TokenField::Text(text) | TokenField::Added { content: text } => text,
        }
    }
}

impl ChatTemplate {
    /// Read the template from tokenizer_config.json in a checkpoint directory.
    pub fn from_dir(dir: &Path) -> Result<Self, InferenceError> {
        let path = dir.join("tokenizer_config.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|error| InferenceError::Load(format!("{}: {error}", path.display())))?;
        Self::from_tokenizer_config(&text)
    }

    /// Parse the text of tokenizer_config.json.
    pub fn from_tokenizer_config(text: &str) -> Result<Self, InferenceError> {
        let config: TokenizerConfig = serde_json::from_str(text)
            .map_err(|error| InferenceError::Load(format!("tokenizer_config.json: {error}")))?;
        let source = match config.chat_template {
            Some(TemplateField::One(source)) => source,
            Some(TemplateField::Named(templates)) => templates
                .into_iter()
                .find(|template| template.name == "default")
                .map(|template| template.template)
                .ok_or_else(|| {
                    InferenceError::Load(
                        "tokenizer_config.json: no chat template is named default".to_string(),
                    )
                })?,
            None => {
                return Err(InferenceError::Load(
                    "tokenizer_config.json has no chat_template".to_string(),
                ))
            }
        };
        let mut environment = Environment::new();
        minijinja_contrib::add_to_environment(&mut environment);
        environment
            // these templates were written for python, so they call things like text.strip().
            // this makes that work in rust.
            .set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
        environment.add_function(
            // the template can complain by itself, like "the first message must be from the
            // user".
            "raise_exception",
            |message: String| -> Result<String, minijinja::Error> {
                Err(minijinja::Error::new(ErrorKind::InvalidOperation, message))
            },
        );
        environment
            .add_template_owned(TEMPLATE, source)
            .map_err(|error| InferenceError::Load(format!("chat template: {error}")))?;
        Ok(Self {
            environment,
            bos_token: config
                .bos_token
                .map(TokenField::into_text)
                .unwrap_or_default(),
            eos_token: config.eos_token.map(TokenField::into_text),
        })
    }

    /// Render a conversation into prompt text, ending with the opening of an assistant turn.
    pub fn render(&self, messages: &[ChatMessage]) -> Result<String, InferenceError> {
        if messages.is_empty() {
            return Err(InferenceError::InvalidRequest(
                "a chat needs at least one message".to_string(),
            ));
        }
        let template = self
            .environment
            .get_template(TEMPLATE)
            .map_err(|error| InferenceError::Runtime(format!("chat template: {error}")))?;
        template
            .render(minijinja::context! {
                messages => messages,
                // ends the text with "assistant:" (in the markers of the model). without it the
                // model could just write the next user message for us.
                add_generation_prompt => true,
                bos_token => &self.bos_token,
                eos_token => self.eos_token.as_deref().unwrap_or_default(),
            })
            .map_err(|error| InferenceError::InvalidRequest(format!("chat template: {error}")))
    }

    /// The end-of-sequence token text the tokenizer config names, if any.
    pub fn eos_text(&self) -> Option<&str> {
        self.eos_token.as_deref()
    }
}

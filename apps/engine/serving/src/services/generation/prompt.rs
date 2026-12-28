//! Putting passages and messages into the text the model reads.

use piramid_model::inference::tokenizer::ChatMessage;

use crate::services::api::{MessageDto, PassageDto};

/// Role of the message that holds the rules and the background of a conversation.
const SYSTEM_ROLE: &str = "system";

pub(super) fn to_chat_message(message: MessageDto) -> ChatMessage {
    ChatMessage {
        role: message.role,
        content: message.content,
    }
}

/// Passages as a numbered block placed before a prompt.
pub(super) fn passages_block(passages: &[PassageDto]) -> String {
    let mut block = String::new();
    for (index, passage) in passages.iter().enumerate() {
        block.push_str(&format!("[{}] {}\n\n", index + 1, passage.text));
    }
    block
}

// why the system message? its the "rules and background" place, so the model doesnt think the
// user wrote these passages. and if there is one already we add to it, because some
// templates only allow one, at the very start.
/// Put passages in the system message, creating one at the front when there is none.
pub fn insert_passages(messages: &mut Vec<ChatMessage>, passages: &[PassageDto]) {
    let instructions = format!(
        "Answer using these passages where they are relevant.\n\n{}",
        passages_block(passages)
    );
    let content = instructions.trim_end();
    match messages.first_mut() {
        Some(first) if first.role == SYSTEM_ROLE => {
            first.content.push_str("\n\n");
            first.content.push_str(content);
        }
        _ => {
            let system_message = ChatMessage {
                role: SYSTEM_ROLE.to_string(),
                content: content.to_string(),
            };
            messages.insert(0, system_message);
        }
    }
}

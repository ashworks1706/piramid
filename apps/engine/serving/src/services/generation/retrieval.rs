//! Finding the passages that go in front of a prompt.

use std::time::Instant;

use piramid_core::error::Result;
use piramid_core::validation::invalid_request;
use piramid_core::Hit;
use piramid_database::search::SearchParams;
use piramid_model::inference::tokenizer::ChatMessage;

use crate::services::api::{PassageDto, RetrievalDto, RetrievedDto};
use crate::services::duration::timing_ms;
use crate::services::embeddings::{embed_query, require_embedder};
use crate::state::SharedState;

// the last question is what the user wants to know now. searching with the whole chat would mix
// all the old topics in.
/// The query retrieval embeds for a conversation: the given query, or the last user message.
pub fn chat_retrieval_query<'a>(
    retrieval: &'a RetrievalDto,
    messages: &'a [ChatMessage],
) -> Result<&'a str> {
    if let Some(query) = retrieval.query.as_deref() {
        return Ok(query);
    }
    messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .map(|message| message.content.as_str())
        .ok_or_else(|| invalid_request("retrieval needs a query or a user message to search with"))
}

/// Embeds the query and searches the collection of the request for the nearest passages.
pub(super) async fn retrieve(
    state: &SharedState,
    retrieval: &RetrievalDto,
    query: &str,
) -> Result<RetrievedDto> {
    if retrieval.k == 0 {
        return Err(invalid_request("retrieval.k must be >= 1"));
    }
    let handle = state.get_existing_collection(&retrieval.collection)?;
    let embedder = require_embedder(state)?;
    let embedded = embed_query(state, embedder, query).await?;

    let start = Instant::now();
    let hits = {
        let collection = state.read_collection(&retrieval.collection, &handle);
        collection.search(
            &embedded.vector,
            retrieval.k,
            collection.metric(),
            SearchParams::default(),
        )?
    };
    let search_duration = start.elapsed();

    Ok(RetrievedDto {
        collection: retrieval.collection.clone(),
        passages: hits.into_iter().map(hit_to_passage).collect(),
        embed_ms: timing_ms(embedded.duration),
        search_ms: timing_ms(search_duration),
    })
}

fn hit_to_passage(hit: Hit) -> PassageDto {
    PassageDto {
        id: hit.document.id.to_string(),
        score: hit.score,
        text: hit.document.text,
    }
}

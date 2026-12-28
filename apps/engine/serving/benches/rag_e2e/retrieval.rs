//! Where an arm finds its passages, and how long finding them takes.

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use piramid_core::config::CollectionConfig;
use piramid_core::metadata::{Metadata, MetadataValue};
use piramid_core::{Document, Hit};
use piramid_database::search::SearchParams;
use piramid_database::{Collection, CollectionOpenOptions};
use piramid_hardware::compute::ExecutionMode;
use piramid_model::embeddings::Embedder;
use piramid_serving::services::api::PassageDto;
use serde::{Deserialize, Serialize};

use super::dataset::{self, Question};
use super::failure::{Context, Failure};
use super::plan::{self, Arm, Plan};
use super::report::millis;

/// Metadata field holding the dataset id of a stored passage.
const PASSAGE_ID: &str = "passage_id";

/// Documents per insert.
const INSERT_BATCH: usize = 256;

/// A passage with the vector stored for it.
pub struct EmbeddedPassage {
    id: String,
    text: String,
    vector: Vec<f32>,
}

/// Embeds every distinct passage of the questions.
pub async fn embed_passages(
    embedder: &dyn Embedder,
    questions: &[Question],
) -> Result<Vec<EmbeddedPassage>, Failure> {
    let passages = dataset::unique_passages(questions);
    let mut embedded = Vec::with_capacity(passages.len());
    for passage in passages {
        let response = embedder
            .embed(&passage.text)
            .await
            .context(&format!("embed passage {}", passage.id))?;
        embedded.push(EmbeddedPassage {
            id: passage.id.clone(),
            text: passage.text.clone(),
            vector: response.embedding,
        });
    }
    Ok(embedded)
}

/// Passages found for one question and how long each step took.
pub struct Retrieved {
    /// The passages, best first.
    pub passages: Vec<PassageDto>,
    /// The dataset id of each passage, in the same order.
    pub passage_ids: Vec<String>,
    /// Embedding the question. None when the server did it.
    pub embed_ms: Option<f64>,
    /// Searching the collection.
    pub search_ms: Option<f64>,
    /// Reading ids and texts out of the hits. None when the server did it.
    pub fetch_ms: Option<f64>,
}

/// Where a retrieving arm finds passages.
pub enum Source {
    /// An in-process collection searched with a strategy.
    Local {
        /// The collection holding the passages.
        collection: Box<Collection>,
        /// The strategy the scan runs on.
        mode: ExecutionMode,
    },
    /// A piramid server.
    Http {
        /// The client requests are sent with.
        client: reqwest::Client,
        /// The search/text endpoint.
        url: String,
    },
}

impl Source {
    /// Stores the passages where arm searches them. None for the arm that searches nothing.
    pub async fn open(
        arm: Arm,
        plan: &Plan,
        scratch: &Path,
        passages: &[EmbeddedPassage],
    ) -> Result<Option<Self>, Failure> {
        let source = match arm {
            Arm::ClosedBook => return Ok(None),
            Arm::BeforePrefillHost => {
                Self::open_local(scratch, arm, ExecutionMode::Auto.resolve(), passages)?
            }
            Arm::BeforePrefillDevice => {
                Self::open_local(scratch, arm, ExecutionMode::Gpu, passages)?
            }
            Arm::BeforePrefillHttp => Self::open_http(plan, passages).await?,
        };
        Ok(Some(source))
    }

    fn open_local(
        scratch: &Path,
        arm: Arm,
        mode: ExecutionMode,
        passages: &[EmbeddedPassage],
    ) -> Result<Self, Failure> {
        let dir = scratch.join(arm.as_str());
        if dir.exists() {
            std::fs::remove_dir_all(&dir).context(&format!("clear {}", dir.display()))?;
        }
        std::fs::create_dir_all(&dir).context(&format!("create {}", dir.display()))?;

        let path = dir.join("passages.db").display().to_string();
        let config = CollectionConfig {
            execution: mode,
            ..CollectionConfig::default()
        };
        let mut collection =
            Collection::open_with_options(&path, CollectionOpenOptions::from(config))
                .context(&format!("open the {} collection", arm.as_str()))?;
        for batch in passages.chunks(INSERT_BATCH) {
            let documents = batch.iter().map(to_document).collect();
            collection.insert_batch(documents).context(&format!(
                "insert passages into the {} collection",
                arm.as_str()
            ))?;
        }
        Ok(Self::Local {
            collection: Box::new(collection),
            mode,
        })
    }

    async fn open_http(plan: &Plan, passages: &[EmbeddedPassage]) -> Result<Self, Failure> {
        let url = plan.search_url.clone().ok_or_else(|| {
            Failure("before-prefill-http needs PIRAMID_BENCH_SEARCH_URL".to_string())
        })?;
        let vectors_url = format!("{}/vectors", plan::collection_url(&url)?);
        let client = reqwest::Client::new();
        for batch in passages.chunks(INSERT_BATCH) {
            client
                .post(&vectors_url)
                .json(&InsertBody::new(batch))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .context(&format!("insert passages at {vectors_url}"))?;
        }
        Ok(Self::Http { client, url })
    }

    /// The best k passages for a question.
    pub async fn retrieve(
        &self,
        embedder: &dyn Embedder,
        question: &str,
        k: usize,
    ) -> Result<Retrieved, Failure> {
        match self {
            Self::Local { collection, mode } => {
                retrieve_local(collection, *mode, embedder, question, k).await
            }
            Self::Http { client, url } => retrieve_http(client, url, question, k).await,
        }
    }
}

async fn retrieve_local(
    collection: &Collection,
    mode: ExecutionMode,
    embedder: &dyn Embedder,
    question: &str,
    k: usize,
) -> Result<Retrieved, Failure> {
    let embed_started = Instant::now();
    let embedded = embedder
        .embed(question)
        .await
        .context("embed the question")?;
    let embed_ms = millis(embed_started.elapsed());

    let search_started = Instant::now();
    let params = SearchParams {
        mode,
        ..SearchParams::default()
    };
    let hits = collection
        .search(&embedded.embedding, k, collection.metric(), params)
        .context("search the collection")?;
    let search_ms = millis(search_started.elapsed());

    let fetch_started = Instant::now();
    let mut passages = Vec::with_capacity(hits.len());
    let mut passage_ids = Vec::with_capacity(hits.len());
    for hit in hits {
        passage_ids.push(stored_passage_id(&hit)?);
        passages.push(PassageDto {
            id: hit.document.id.to_string(),
            score: hit.score,
            text: hit.document.text,
        });
    }
    Ok(Retrieved {
        passages,
        passage_ids,
        embed_ms: Some(embed_ms),
        search_ms: Some(search_ms),
        fetch_ms: Some(millis(fetch_started.elapsed())),
    })
}

async fn retrieve_http(
    client: &reqwest::Client,
    url: &str,
    question: &str,
    k: usize,
) -> Result<Retrieved, Failure> {
    let response: SearchBody = client
        .post(url)
        .json(&serde_json::json!({ "query": question, "k": k }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .context(&format!("search at {url}"))?
        .json()
        .await
        .context(&format!("read the search response of {url}"))?;
    // one question asked, so one list of hits comes back.
    let hits = response
        .results
        .into_iter()
        .next()
        .ok_or_else(|| Failure(format!("the search response of {url} holds no result list")))?;

    let mut passages = Vec::with_capacity(hits.len());
    let mut passage_ids = Vec::with_capacity(hits.len());
    for hit in hits {
        passage_ids.push(hit.passage_id()?);
        passages.push(PassageDto {
            id: hit.id,
            score: hit.score,
            text: hit.text,
        });
    }
    Ok(Retrieved {
        passages,
        passage_ids,
        embed_ms: None,
        search_ms: Some(response.latency_ms),
        fetch_ms: None,
    })
}

fn to_document(passage: &EmbeddedPassage) -> Document {
    let metadata: Metadata = HashMap::from([(
        PASSAGE_ID.to_string(),
        MetadataValue::String(passage.id.clone()),
    )]);
    Document::with_metadata(passage.vector.clone(), passage.text.clone(), metadata)
}

fn stored_passage_id(hit: &Hit) -> Result<String, Failure> {
    hit.document
        .metadata
        .get(PASSAGE_ID)
        .and_then(MetadataValue::as_string)
        .map(str::to_owned)
        .ok_or_else(|| Failure(format!("document {} has no {PASSAGE_ID}", hit.document.id)))
}

/// The body of a vectors insert on the server.
#[derive(Serialize)]
struct InsertBody<'a> {
    vectors: Vec<&'a [f32]>,
    texts: Vec<&'a str>,
    metadata: Vec<HashMap<&'static str, &'a str>>,
}

impl<'a> InsertBody<'a> {
    fn new(passages: &'a [EmbeddedPassage]) -> Self {
        Self {
            vectors: passages
                .iter()
                .map(|passage| passage.vector.as_slice())
                .collect(),
            texts: passages
                .iter()
                .map(|passage| passage.text.as_str())
                .collect(),
            metadata: passages
                .iter()
                .map(|passage| HashMap::from([(PASSAGE_ID, passage.id.as_str())]))
                .collect(),
        }
    }
}

/// The part of a search/text response the harness reads.
#[derive(Deserialize)]
struct SearchBody {
    results: Vec<Vec<HitBody>>,
    latency_ms: f64,
}

/// One hit of a search/text response.
#[derive(Deserialize)]
struct HitBody {
    id: String,
    score: f32,
    text: String,
    metadata: HashMap<String, serde_json::Value>,
}

impl HitBody {
    fn passage_id(&self) -> Result<String, Failure> {
        self.metadata
            .get(PASSAGE_ID)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Failure(format!("hit {} has no {PASSAGE_ID}", self.id)))
    }
}

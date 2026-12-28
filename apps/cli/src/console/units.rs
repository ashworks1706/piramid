//! The catalog: every unit the repo can run, in sidebar order.

// just a list. the work itself is in the justfile, so the console and your terminal always do
// exactly the same thing.

use crate::console::types::{Group, Unit};

/// Everything the console knows how to run, with the serve unit at server_url.
pub fn catalog(server_url: &str) -> Vec<Unit> {
    let mut units = processes(server_url);
    units.extend(tasks());
    units
}

fn processes(server_url: &str) -> Vec<Unit> {
    vec![
        process(
            "serve",
            &["serve"],
            "piramid serve, default build: HTTP API, no model backend",
            server_url,
        ),
        process(
            "web",
            &["web"],
            "dev server, hot reload; :web-preview for the real build",
            "http://localhost:3000",
        ),
    ]
}

fn tasks() -> Vec<Unit> {
    vec![
        recipe(&["doctor"], "required tools, .env, hooks"),
        recipe(&["bootstrap"], "everything a fresh clone needs"),
        recipe(&["setup"], "fetch every unit's dependencies"),
        recipe(
            &["check"],
            "the gate: fmt, clippy, tests, layering, website",
        ),
        recipe(&["check-rust"], "fmt, clippy, tests, dependency direction"),
        recipe(&["check-website"], "eslint over the website"),
        recipe(&["fmt"], "format every unit in place"),
        recipe(
            &["check-features"],
            "compile-check gpu-cuda, inference-candle, all features",
        ),
        recipe(&["doc"], "rustdoc, warnings are errors"),
        recipe(&["bench"], "criterion, results in target/criterion"),
        recipe(
            &["bench-rag"],
            "end-to-end RAG benchmark; PIRAMID_BENCH_MODEL, _DATASET, _EMBEDDING",
        ),
        recipe(
            &["test-model"],
            "generation on the checkpoint in PIRAMID_TEST_MODEL",
        ),
        recipe(
            &["test-model-gpu"],
            "test-model with gpu-cuda, on the local CUDA device",
        ),
        recipe(&["test-gpu"], "device tests on the local CUDA device"),
        recipe(&["audit"], "advisories, bans, licences, sources"),
        named_recipe(
            "support-bundle",
            &["piramid", "support-bundle"],
            "diagnostics for a serve bug report",
        ),
        recipe(&["web-build"], "production build of the website"),
        recipe(&["web-shots"], "screenshots into target/screenshots"),
    ]
}

/// A one-shot recipe. The id is the recipe line itself, arguments included.
pub fn task(args: &[String], hint: &str) -> Unit {
    Unit {
        id: args.join(" "),
        group: Group::Tasks,
        args: args.to_vec(),
        hint: hint.into(),
        url: None,
    }
}

/// A task of the catalog, named after its command line.
fn recipe(args: &[&str], hint: &str) -> Unit {
    task(&to_strings(args), hint)
}

/// A task of the catalog whose name is not its command line.
fn named_recipe(id: &str, args: &[&str], hint: &str) -> Unit {
    Unit {
        id: id.into(),
        ..recipe(args, hint)
    }
}

fn process(id: &str, args: &[&str], hint: &str, url: &str) -> Unit {
    Unit {
        id: id.into(),
        group: Group::Apps,
        args: to_strings(args),
        hint: hint.into(),
        url: Some(url.into()),
    }
}

fn to_strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

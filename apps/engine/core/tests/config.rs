#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "assertions in tests"
)]
//! Configuration parsing, defaults and validation.

use piramid_core::config::{
    Config, ConsoleConfig, HardwareProfile, IndexConfig, IvfConfig, LogLevel, QuantizationLevel,
    QuantizationStage,
};
use piramid_hardware::compute::Metric;

#[test]
fn the_default_config_round_trips_through_yaml() {
    let config = Config::default();
    let yaml = yaml_serde::to_string(&config).unwrap();
    let parsed: Config = yaml_serde::from_str(&yaml).unwrap();

    assert_eq!(config, parsed);
    assert!(yaml.contains("startup:"));
    assert!(yaml.contains("runtime:"));
}

#[test]
fn an_empty_file_is_all_defaults() {
    let config: Config = yaml_serde::from_str("{}").unwrap();

    assert_eq!(config, Config::default());
    assert_eq!(config.startup.bind, "127.0.0.1:6333");
    assert_eq!(config.startup.hardware.profile, HardwareProfile::CpuOnly);
    assert_eq!(config.startup.logging.level, LogLevel::Info);
    assert_eq!(
        config.runtime.quantization.stage,
        QuantizationStage::Disabled
    );
    assert!(config.runtime.search.parallel);
    config.validate().unwrap();
}

#[test]
fn a_partial_file_defaults_the_rest() {
    let yaml = r"
startup:
  bind: 127.0.0.1:7000
runtime:
  search:
    metric: euclidean
";
    let config: Config = yaml_serde::from_str(yaml).unwrap();

    assert_eq!(config.startup.bind, "127.0.0.1:7000");
    assert_eq!(config.runtime.search.metric, Metric::Euclidean);
    assert!(config.runtime.search.parallel);
    assert_eq!(config.startup.logging.level, LogLevel::Info);
    config.validate().unwrap();
}

#[test]
fn a_misspelled_key_is_an_error_rather_than_a_silent_default() {
    let yaml = r"
runtime:
  search:
    paralel: true
";
    let err = yaml_serde::from_str::<Config>(yaml)
        .unwrap_err()
        .to_string();
    assert!(err.contains("paralel"), "{err}");
}

#[test]
fn a_setting_in_the_wrong_block_is_an_error() {
    let yaml = r"
runtime:
  bind: 127.0.0.1:7000
";
    assert!(yaml_serde::from_str::<Config>(yaml).is_err());
}

#[test]
fn the_search_metric_defaults_to_cosine_and_parses_every_metric() {
    assert_eq!(Config::default().runtime.search.metric, Metric::Cosine);
    for (name, metric) in [
        ("cosine", Metric::Cosine),
        ("euclidean", Metric::Euclidean),
        ("dot", Metric::DotProduct),
    ] {
        let config: Config =
            yaml_serde::from_str(&format!("runtime:\n  search:\n    metric: {name}\n")).unwrap();
        assert_eq!(config.runtime.search.metric, metric);
        assert_eq!(config.to_collection_config().search.metric, metric);
    }
    assert!(yaml_serde::from_str::<Config>("runtime:\n  search:\n    metric: hamming\n").is_err());
}

#[test]
fn removed_index_and_cache_keys_are_unknown() {
    for yaml in [
        "runtime:\n  index:\n    type: flat\n",
        "runtime:\n  cache:\n    metadata:\n      enabled: true\n",
        "runtime:\n  search:\n    ef: 64\n",
        "runtime:\n  search:\n    nprobe: 4\n",
        "runtime:\n  search:\n    filter_overfetch: 10\n",
        "startup:\n  logging:\n    indexing: true\n",
    ] {
        let err = yaml_serde::from_str::<Config>(yaml)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown field"), "{yaml}: {err}");
    }
}

#[test]
fn the_index_defaults_to_exact_and_parses_an_ivf_block() {
    assert_eq!(
        Config::default().runtime.search.index,
        IndexConfig::Exact {}
    );

    let config: Config = yaml_serde::from_str(
        "runtime:\n  search:\n    index:\n      kind: ivf\n      nlist: 64\n      nprobe: 4\n",
    )
    .unwrap();
    let IndexConfig::Ivf(ivf) = config.runtime.search.index else {
        panic!(
            "expected an ivf index, got {:?}",
            config.runtime.search.index
        );
    };
    assert_eq!(ivf.nlist, Some(64));
    assert_eq!(ivf.nprobe, 4);
    assert_eq!(ivf.train_after, IvfConfig::default().train_after);
    assert_eq!(ivf.max_iterations, IvfConfig::default().max_iterations);
    config.validate().unwrap();
    assert_eq!(
        config.to_collection_config().search.index,
        IndexConfig::Ivf(ivf)
    );
}

#[test]
fn an_ivf_key_under_an_exact_index_is_an_unknown_field() {
    let err = yaml_serde::from_str::<Config>(
        "runtime:\n  search:\n    index:\n      kind: exact\n      nprobe: 4\n",
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("unknown field"), "{err}");
}

#[test]
fn an_ivf_index_that_cannot_be_trained_or_probed_is_refused() {
    let refused = [
        IvfConfig {
            nprobe: 0,
            ..IvfConfig::default()
        },
        IvfConfig {
            nlist: Some(0),
            ..IvfConfig::default()
        },
        IvfConfig {
            max_iterations: 0,
            ..IvfConfig::default()
        },
        IvfConfig {
            nlist: Some(16),
            train_after: 8,
            ..IvfConfig::default()
        },
        IvfConfig {
            nlist: Some(4),
            nprobe: 8,
            ..IvfConfig::default()
        },
        IvfConfig {
            nprobe: 8,
            train_after: 4,
            ..IvfConfig::default()
        },
    ];
    for ivf in refused {
        let mut config = Config::default();
        config.runtime.search.index = IndexConfig::Ivf(ivf);
        let err = config.validate().unwrap_err();
        assert!(err.contains("runtime.search.index"), "{ivf:?}: {err}");
    }
}

#[test]
fn unimplemented_settings_are_rejected_rather_than_ignored() {
    let mut cfg = Config::default();

    for level in [
        QuantizationLevel::Int8,
        QuantizationLevel::Pq { subquantizers: 4 },
        QuantizationLevel::Int4,
        QuantizationLevel::Float16,
    ] {
        cfg.runtime.quantization.level = level;
        let err = cfg.validate().unwrap_err();
        assert!(err.contains("runtime.quantization"), "{err}");
    }

    let mut cfg = Config::default();
    cfg.runtime.quantization.stage = QuantizationStage::Resident;
    assert!(cfg.validate().is_err());

    let mut cfg = Config::default();
    cfg.runtime.memory.max_memory_per_collection = Some(1024);
    assert!(cfg.validate().is_err());

    let mut cfg = Config::default();
    cfg.runtime.inference.kv_cache.preemption = piramid_core::config::Preemption::Swap;
    let err = cfg.validate().unwrap_err();
    assert!(err.contains("not implemented"), "{err}");

    let mut cfg = Config::default();
    cfg.runtime.inference.fusion.enabled = true;
    assert!(cfg.validate().unwrap_err().contains("not implemented"));

    let mut cfg = Config::default();
    cfg.runtime.inference.fusion.chunk_tokens = 64;
    cfg.validate().unwrap();
}

#[test]
fn a_bad_bind_address_is_rejected() {
    let mut config = Config::default();
    config.startup.bind = "6333".to_string();
    assert!(config.validate().unwrap_err().contains("address:port"));
}

// Every setting whose subsystem is unimplemented is refused at startup.
#[test]
fn every_unimplemented_subsystem_refuses_to_start() {
    for (name, mutate) in [
        (
            "fusion",
            Box::new(|c: &mut Config| c.runtime.inference.fusion.enabled = true)
                as Box<dyn Fn(&mut Config)>,
        ),
        (
            "fusion top_k",
            Box::new(|c: &mut Config| c.runtime.inference.fusion.top_k = 4),
        ),
        (
            "document_kv",
            Box::new(|c: &mut Config| c.runtime.inference.document_kv.enabled = true),
        ),
        (
            "document_kv max_bytes",
            Box::new(|c: &mut Config| c.runtime.inference.document_kv.max_bytes = Some(1 << 20)),
        ),
        (
            "retrieval bandwidth share",
            Box::new(|c: &mut Config| c.startup.hardware.vram.retrieval_bandwidth_share = 0.5),
        ),
    ] {
        let mut config = Config::default();
        mutate(&mut config);
        let error = config
            .validate()
            .expect_err(&format!("{name} was accepted but nothing implements it"));
        assert!(
            error.contains("not implemented") || error.contains("not enforced"),
            "{name}: error should say so plainly, got {error}"
        );
    }
}

#[test]
fn a_memory_class_profile_supplies_the_memory_budget() {
    use piramid_core::config::HardwareProfile;

    let mut cfg = Config::default();
    cfg.startup.hardware.profile = HardwareProfile::Memory16Gb;
    assert_eq!(
        cfg.startup.hardware.memory_budget(),
        Some(16 * 1024 * 1024 * 1024)
    );

    // An explicit budget wins over what the class would choose.
    cfg.startup.hardware.memory_budget_bytes = Some(4_000_000_000);
    assert_eq!(cfg.startup.hardware.memory_budget(), Some(4_000_000_000));

    // The cpu-only profile implies no budget.
    cfg.startup.hardware.memory_budget_bytes = None;
    cfg.startup.hardware.profile = HardwareProfile::CpuOnly;
    assert_eq!(cfg.startup.hardware.memory_budget(), None);
}

// A host memory budget is refused, from a memory-class profile or set explicitly.
#[test]
fn a_memory_budget_is_refused_until_it_is_enforced() {
    use piramid_core::config::HardwareProfile;

    for profile in [
        HardwareProfile::Memory8Gb,
        HardwareProfile::Memory16Gb,
        HardwareProfile::Memory32Gb,
    ] {
        let mut cfg = Config::default();
        cfg.startup.hardware.profile = profile;
        assert!(cfg.validate().unwrap_err().contains("not enforced"));
    }
    let mut cfg = Config::default();
    cfg.startup.hardware.memory_budget_bytes = Some(1 << 30);
    assert!(cfg.validate().unwrap_err().contains("not enforced"));
}

// The gpu profile refuses a CPU execution mode.
#[test]
fn the_gpu_profile_refuses_a_cpu_execution_mode() {
    use piramid_core::config::HardwareProfile;
    use piramid_hardware::compute::ExecutionMode;

    for execution in [
        ExecutionMode::Auto,
        ExecutionMode::Scalar,
        ExecutionMode::Simd,
        ExecutionMode::Parallel,
    ] {
        let mut cfg = Config::default();
        cfg.startup.hardware.profile = HardwareProfile::Gpu;
        cfg.runtime.execution = execution;
        assert!(cfg.validate().is_err(), "{execution:?}");
    }
}

#[test]
fn memory_class_profiles_round_trip_through_yaml() {
    for name in ["cpu-only", "gpu", "8gb", "16gb", "32gb"] {
        let yaml = format!("startup:\n  hardware:\n    profile: {name}\n");
        let config: Config = yaml_serde::from_str(&yaml).unwrap();
        assert_eq!(config.startup.hardware.profile.as_str(), name);
    }
}

#[test]
fn an_auto_hardware_profile_is_an_unknown_value() {
    let yaml = "startup:\n  hardware:\n    profile: auto\n";
    let err = yaml_serde::from_str::<Config>(yaml)
        .unwrap_err()
        .to_string();
    assert!(err.contains("auto"), "{err}");
}

#[test]
fn a_gpu_block_size_that_is_not_a_warp_multiple_is_rejected() {
    let mut config = Config::default();
    config.startup.hardware.gpu.distance_block_size = 100;
    let error = config.validate().unwrap_err();
    assert!(error.contains("distance_block_size"), "{error}");
}

#[test]
fn embedding_options_and_cache_are_validated() {
    let parse = |yaml: &str| yaml_serde::from_str::<Config>(yaml).unwrap().validate();

    let base = "startup:\n  embedding:\n    provider: openai\n    model: m\n";
    parse(base).unwrap();
    parse(&format!("{base}    options:\n      dimensions: 256\n")).unwrap();
    assert!(parse(&format!("{base}    options: [1, 2]\n"))
        .unwrap_err()
        .contains("options"));
    assert!(parse(&format!("{base}    options:\n      model: other\n"))
        .unwrap_err()
        .contains("'model'"));
    assert!(parse(&format!("{base}    cache:\n      entries: 0\n"))
        .unwrap_err()
        .contains("cache.entries"));
    parse(&format!(
        "{base}    cache:\n      enabled: false\n      entries: 0\n"
    ))
    .unwrap();
}

#[test]
fn enabling_inference_needs_a_model_path_and_a_known_device() {
    let mut cfg = Config::default();
    cfg.runtime.inference.enabled = true;
    assert!(cfg.validate().unwrap_err().contains("model_path"));

    cfg.runtime.inference.model_path = Some("/models/qwen".to_string());
    cfg.validate().unwrap();

    for device in ["gpu", "cuda:", "cuda:x"] {
        cfg.runtime.inference.device = Some(device.to_string());
        assert!(cfg
            .validate()
            .unwrap_err()
            .contains("runtime.inference.device"));
    }
    cfg.runtime.inference.device = Some("cuda:0".to_string());
    assert!(cfg.validate().unwrap_err().contains("profile: gpu"));
    cfg.startup.hardware.profile = piramid_core::config::HardwareProfile::Gpu;
    cfg.runtime.inference.device = Some("cuda:1".to_string());
    assert!(cfg.validate().unwrap_err().contains("device_ordinal"));
}

#[test]
fn a_vram_split_must_fit_the_budget() {
    let mut config = Config::default();
    config.startup.hardware.vram.enabled = true;
    config.validate().unwrap();
    config.startup.hardware.vram.kv_ratio = 0.5;
    assert!(config.validate().unwrap_err().contains("sum"));
}

#[test]
fn a_sampling_temperature_or_penalty_that_is_not_finite_is_rejected() {
    for value in [f32::NAN, f32::INFINITY] {
        let mut config = Config::default();
        config.runtime.inference.sampling.temperature = value;
        assert!(
            config.validate().unwrap_err().contains("temperature"),
            "{value}"
        );

        let mut config = Config::default();
        config.runtime.inference.sampling.repetition_penalty = value;
        assert!(
            config
                .validate()
                .unwrap_err()
                .contains("repetition_penalty"),
            "{value}"
        );
    }
}

#[test]
fn a_zero_embedding_timeout_is_rejected() {
    let yaml = "startup:\n  embedding:\n    provider: openai\n    model: m\n    timeout: 0\n";
    let config: Config = yaml_serde::from_str(yaml).unwrap();
    assert!(config.validate().unwrap_err().contains("timeout"));
}

#[test]
fn the_piramid_embedding_provider_refuses_a_timeout() {
    let base = "startup:\n  embedding:\n    provider: piramid\n    model: /models/e\n";
    let parse = |yaml: &str| yaml_serde::from_str::<Config>(yaml).unwrap().validate();
    parse(base).unwrap();
    assert!(parse(&format!("{base}    timeout: 30\n"))
        .unwrap_err()
        .contains("startup.embedding.timeout: the piramid provider takes none"));
}

#[test]
fn an_unset_base_url_follows_the_address_the_server_binds() {
    let config = ConsoleConfig::default();

    assert_eq!(
        config.resolved_base_url("0.0.0.0:6333"),
        "http://localhost:6333"
    );
    assert_eq!(
        config.resolved_base_url("127.0.0.1:7000"),
        "http://127.0.0.1:7000"
    );
}

#[test]
fn a_set_base_url_wins_so_a_remote_server_can_be_watched() {
    let config = ConsoleConfig {
        base_url: "https://piramid.internal:6333".into(),
        ..ConsoleConfig::default()
    };

    assert_eq!(
        config.resolved_base_url("0.0.0.0:6333"),
        "https://piramid.internal:6333"
    );
}

#[test]
fn zero_valued_knobs_are_refused() {
    let no_lines = ConsoleConfig {
        log_lines: 0,
        ..ConsoleConfig::default()
    };
    assert!(no_lines.validate().is_err());

    let no_interval = ConsoleConfig {
        refresh_secs: 0,
        ..ConsoleConfig::default()
    };
    assert!(no_interval.validate().is_err());
}

#[test]
fn devices_parse_as_cpu_or_a_cuda_ordinal() {
    use piramid_core::config::DeviceSelection;

    assert_eq!(DeviceSelection::parse("cpu").unwrap(), DeviceSelection::Cpu);
    assert_eq!(
        DeviceSelection::parse("cuda:1").unwrap(),
        DeviceSelection::Cuda(1)
    );
    assert!(DeviceSelection::parse("gpu").is_err());
    assert!(DeviceSelection::parse("cuda:x").is_err());
}

#[test]
fn embedding_providers_parse_by_their_lowercase_names() {
    use piramid_core::config::EmbeddingProvider;

    let parse = |yaml: &str| {
        yaml_serde::from_str::<Config>(&format!(
            "startup:\n  embedding:\n    provider: {yaml}\n    model: m\n"
        ))
    };
    for provider in [
        EmbeddingProvider::OpenAI,
        EmbeddingProvider::Ollama,
        EmbeddingProvider::Piramid,
    ] {
        let cfg = parse(provider.as_str()).unwrap();
        assert_eq!(cfg.startup.embedding.unwrap().provider, provider);
    }
    assert!(parse("unknown").is_err());
    assert!(parse("OpenAI").is_err());
}

#[test]
fn piramid_embedding_options_default_and_refuse_unknown_keys() {
    let parse = |options: &str| {
        yaml_serde::from_str::<Config>(&format!(
            "startup:\n  embedding:\n    provider: piramid\n    model: /models/e\n{options}"
        ))
        .unwrap()
        .startup
        .embedding
        .unwrap()
    };

    let options = parse("").piramid_options().unwrap();
    assert_eq!(options.device, "cpu");
    assert_eq!(options.max_tokens, 512);
    for (options, field) in [
        ("    options:\n      pooling: mean\n", "pooling"),
        ("    options:\n      max_tokens: 0\n", "max_tokens"),
        ("    options:\n      device: gpu\n", "device"),
    ] {
        let error = parse(options).validate().unwrap_err();
        assert!(error.contains(field), "{error}");
    }
}

#[test]
fn an_unset_inference_device_follows_the_hardware_profile() {
    let mut config = Config::default();
    assert_eq!(
        config
            .runtime
            .inference
            .resolved_device(&config.startup.hardware),
        "cpu"
    );

    config.startup.hardware.profile = HardwareProfile::Gpu;
    config.startup.hardware.gpu.device_ordinal = 2;
    assert_eq!(
        config
            .runtime
            .inference
            .resolved_device(&config.startup.hardware),
        "cuda:2"
    );

    config.runtime.inference.device = Some("cpu".into());
    assert_eq!(
        config
            .runtime
            .inference
            .resolved_device(&config.startup.hardware),
        "cpu"
    );
}

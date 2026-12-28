//! Loading: defaults, then the file, then environment overrides, then secrets from the environment.

// four layers, and the later one always wins:
// 1. the defaults in the code
// 2. the yaml file
// 3. PIRAMID__... environment variables
// 4. --port and --data-dir from the command line
//
// why merge raw yaml first and only then turn it into the Config struct? because like this a
// variable is just "put this value at this place in the tree". no list of allowed variables, a
// new setting works automatically.

use std::env::{self, VarError};
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;

use yaml_serde::{Mapping, Value};

use crate::config::{ApiKey, Config, EmbeddingProvider, API_KEY_ENV};
use crate::error::ConfigError;

/// Name of the environment variable holding the key for the openai embedding provider.
const OPENAI_API_KEY_ENV: &str = "OPENAI_API_KEY";

/// Prefix and separator for overrides, e.g. PIRAMID__RUNTIME__WAL__MAX_LOG_SIZE=1024.
const ENV_PREFIX: &str = "PIRAMID__";
const ENV_SEPARATOR: &str = "__";

/// Where configuration comes from: a file, and command-line values applied over it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigSource {
    /// The file to read. None reads CONFIG_FILE, or no file when that is unset.
    pub file: Option<PathBuf>,
    /// Replaces the port of startup.bind and keeps its host.
    pub port: Option<u16>,
    /// Replaces startup.data_dir.
    pub data_dir: Option<String>,
}

/// Read CONFIG_FILE, apply PIRAMID__ overrides, read the API keys, then validate.
pub fn load() -> Result<Config, ConfigError> {
    load_from(&ConfigSource::default())
}

/// Read the file of a source, apply PIRAMID__ overrides and its values, read secrets, then validate.
pub fn load_from(source: &ConfigSource) -> Result<Config, ConfigError> {
    let path = match &source.file {
        Some(path) => Some(path.clone()),
        None => env::var_os("CONFIG_FILE").map(PathBuf::from),
    };
    let mut document = read_file(path)?;
    apply_env_overrides(&mut document)?;

    let mut config: Config = yaml_serde::from_value(document)
        .map_err(|error| ConfigError::Invalid(error.to_string()))?;
    apply_command_line(&mut config, source)?;
    apply_secrets(&mut config)?;
    config.validate().map_err(ConfigError::Invalid)?;
    Ok(config)
}

/// Read the configuration file into an untyped document, or an empty one when there is none.
fn read_file(path: Option<PathBuf>) -> Result<Value, ConfigError> {
    let Some(path) = path else {
        return Ok(Value::Mapping(Mapping::new()));
    };
    let path_shown = path.display();
    let text = fs::read_to_string(&path).map_err(|error| {
        ConfigError::File(format!(
            "failed to read CONFIG_FILE '{path_shown}': {error}"
        ))
    })?;

    let parsed = match path.extension().and_then(std::ffi::OsStr::to_str) {
        Some("yaml" | "yml") => yaml_serde::from_str::<Value>(&text).map_err(|error| {
            ConfigError::File(format!("failed to parse YAML '{path_shown}': {error}"))
        })?,
        Some("json") => serde_json::from_str::<Value>(&text).map_err(|error| {
            ConfigError::File(format!("failed to parse JSON '{path_shown}': {error}"))
        })?,
        _ => {
            return Err(ConfigError::File(format!(
            "unsupported CONFIG_FILE extension for '{path_shown}', expected .yaml, .yml, or .json"
        )))
        }
    };

    // An empty file parses as null and takes every default.
    Ok(match parsed {
        Value::Null => Value::Mapping(Mapping::new()),
        other => other,
    })
}

// PIRAMID__RUNTIME__WAL__ENABLED=false -> runtime.wal.enabled = false. two underscores between
// the levels, because the names have single ones inside already (max_log_size).
/// Merge every PIRAMID__ variable into the document at the path its name spells out.
fn apply_env_overrides(document: &mut Value) -> Result<(), ConfigError> {
    let mut overrides: Vec<(String, String)> = Vec::new();
    for (name, raw) in env::vars_os() {
        if !name.as_encoded_bytes().starts_with(ENV_PREFIX.as_bytes()) {
            continue;
        }
        let (Some(name_text), Some(raw_text)) = (name.to_str(), raw.to_str()) else {
            return Err(ConfigError::Env {
                name: name.to_string_lossy().into_owned(),
                reason: "not valid UTF-8".to_string(),
            });
        };
        overrides.push((name_text.to_string(), raw_text.to_string()));
    }
    // Overrides are applied in sorted order.
    overrides.sort();

    for (name, raw) in overrides {
        let path: Vec<String> = name[ENV_PREFIX.len()..]
            .split(ENV_SEPARATOR)
            .map(str::to_lowercase)
            .collect();
        if path.iter().any(String::is_empty) {
            return Err(ConfigError::Env {
                name: name.clone(),
                reason: "empty path segment".to_string(),
            });
        }
        // Values are parsed as YAML scalars. Anything that does not parse stays a string.
        let value = yaml_serde::from_str::<Value>(&raw).unwrap_or_else(|_| Value::String(raw));
        insert_at_path(document, &path, value)
            .map_err(|reason| ConfigError::Env { name, reason })?;
    }
    Ok(())
}

/// Put the --port and --data-dir values of a source over the loaded configuration.
fn apply_command_line(config: &mut Config, source: &ConfigSource) -> Result<(), ConfigError> {
    let startup = &mut config.startup;
    if let Some(port) = source.port {
        let mut address: SocketAddr = startup.bind.parse().map_err(|_| {
            ConfigError::Invalid(format!(
                "--port cannot be applied: startup.bind '{}' is not an address:port",
                startup.bind
            ))
        })?;
        address.set_port(port);
        startup.bind = address.to_string();
    }
    if let Some(data_dir) = &source.data_dir {
        startup.data_dir = data_dir.clone();
    }
    Ok(())
}

// keys only come from the environment. a config file gets copied, committed, posted in a chat. a
// key inside would travel with it.
/// Fill in the API keys from their environment variables.
fn apply_secrets(config: &mut Config) -> Result<(), ConfigError> {
    let startup = &mut config.startup;
    startup.http.auth.api_key = read_server_api_key()?;
    if let Some(embedding) = &mut startup.embedding {
        if embedding.provider == EmbeddingProvider::OpenAI {
            embedding.api_key = read_env(OPENAI_API_KEY_ENV)?;
        }
    }
    Ok(())
}

/// Read an environment variable. None when it is unset, an error when it is not UTF-8.
fn read_env(name: &str) -> Result<Option<String>, ConfigError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => Err(ConfigError::Env {
            name: name.to_string(),
            reason: "not valid UTF-8".to_string(),
        }),
    }
}

/// Read the server API key from PIRAMID_API_KEY. None when it is unset.
fn read_server_api_key() -> Result<Option<ApiKey>, ConfigError> {
    let Some(key) = read_env(API_KEY_ENV)? else {
        return Ok(None);
    };
    ApiKey::new(key)
        .map(Some)
        .map_err(|reason| ConfigError::Env {
            name: API_KEY_ENV.to_string(),
            reason: format!("{reason}; unset it, or set it to the key clients must send"),
        })
}

/// Write the value at the given path, creating intermediate mappings.
fn insert_at_path(document: &mut Value, path: &[String], value: Value) -> Result<(), String> {
    let Some((leaf, parents)) = path.split_last() else {
        return Err("no path".to_string());
    };
    let mut section = document;
    for segment in parents {
        let key = Value::String(segment.clone());
        let Value::Mapping(entries) = section else {
            return Err(format!("'{segment}' is not a section"));
        };
        section = entries
            .entry(key)
            .or_insert_with(|| Value::Mapping(Mapping::new()));
    }
    let Value::Mapping(entries) = section else {
        return Err(format!("'{leaf}' is not a section"));
    };
    entries.insert(Value::String(leaf.clone()), value);
    Ok(())
}

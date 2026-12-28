//! Reloading the configuration while the server runs.

use std::sync::atomic::Ordering;

use piramid_core::config::{loader, CollectionConfig, Config};
use piramid_core::error::{Result, ServerError};
use piramid_core::validation::invalid_request;

use super::AppState;

impl AppState {
    // check everything first and change after. if collection 5 of 10 says no in the middle, half
    // of them would be on the new config and half on the old one.
    /// Re-reads config from the boot source and applies its runtime block to open collections.
    pub fn reload_config(&self) -> Result<Config> {
        let new_config = loader::load_from(&self.config_source)
            .map_err(|error| invalid_request(error.to_string()))?;
        let collection_config = new_config.to_collection_config();

        self.ensure_boot_settings_unchanged(&new_config)?;
        self.ensure_open_collections_accept(&collection_config)?;

        *self.app_config.write() = new_config.clone();
        // A collection opened after the swap already has the new configuration.
        self.apply_to_open_collections(&collection_config)?;

        self.config_last_reload
            .store(piramid_core::clock::unix_secs()?, Ordering::Relaxed);
        Ok(new_config)
    }

    /// Time of startup or of the last successful reload, in seconds since the Unix epoch.
    pub fn last_reload_unix_secs(&self) -> u64 {
        self.config_last_reload.load(Ordering::Relaxed)
    }

    /// Error when the new configuration changes a setting that is only read at boot.
    fn ensure_boot_settings_unchanged(&self, new_config: &Config) -> Result<()> {
        if new_config.startup != self.booted_with {
            return Err(invalid_request(
                "the startup block changed; those settings are applied at boot, so this needs a restart",
            ));
        }
        if new_config.runtime.inference != self.booted_inference {
            return Err(invalid_request(
                "runtime.inference changed; the model is loaded with it at boot, so this needs a restart",
            ));
        }
        Ok(())
    }

    /// Error when an open collection would have to be reopened to take the new settings.
    fn ensure_open_collections_accept(&self, collection_config: &CollectionConfig) -> Result<()> {
        for (name, handle) in self.collection_manager.loaded_collections() {
            if let Some(setting) = handle.read().setting_needing_reopen(collection_config) {
                return Err(invalid_request(format!(
                    "{setting} changed, and collection '{name}' is open; it applies when a \
                     collection is opened, so this needs a restart"
                )));
            }
        }
        Ok(())
    }

    fn apply_to_open_collections(&self, collection_config: &CollectionConfig) -> Result<()> {
        for (name, handle) in self.collection_manager.loaded_collections() {
            handle
                .write()
                .apply_live_settings(collection_config)
                .map_err(|error| {
                    ServerError::Internal(format!(
                        "collection '{name}' opened while the reload was applied and refused it: \
                         {error}"
                    ))
                })?;
        }
        Ok(())
    }
}

use cardwire_core::modes::types::Modes;
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::{
    fs::{create_dir, read_to_string, write},
    io::{self, ErrorKind},
    path::Path,
};

use crate::{CONFIG_PATH, errors::Result};

#[derive(Debug, Deserialize, Serialize, Default, Clone)]
#[serde(default)]
pub struct CardwireConfig {
    pub global_settings: Settings,
    pub experimental_features: ExperimentalFeatures,
    pub ebpf: Ebpf,
    pub internal_whitelist: InternalWhitelist,
    pub switcheroo: SwitcherooControlShim,
}

impl CardwireConfig {
    pub fn build() -> Result<CardwireConfig> {
        // first check if /etc/cardwire (or other) exit
        let config_path = Path::new(&CONFIG_PATH);

        // create the folder if it doesnt exist
        if !config_path.exists() {
            info!(
                "[CONFIG] {} doesn't exist, creating the directory...",
                CONFIG_PATH
            );
            // propagate the error if this fail
            create_dir(CONFIG_PATH)?;
        }

        let config_file = config_path.join("cardwire.toml");

        // Config doesnt exist, create a new one with default values
        if !config_file.exists() {
            let cardwire_config = CardwireConfig::default();
            info!("[CONFIG]: Creating default cardwire config",);
            let conf_toml = toml::to_string_pretty(&cardwire_config)?;
            // write
            write(&config_file, conf_toml)?;
            info!("[CONFIG]: wrote config to {:?}", config_file);
            Ok(cardwire_config)
        } else {
            // config alr exist, verify if it's the old one that needs to be migrated or not
            let config_content = read_to_string(&config_file)?;
            // an old setting, we need to migrate the config
            if config_content.contains("auto_apply_gpu_state") {
                warn!("[CONFIG]: detected old cardwire config, migrating...");

                let cardwire_config = match toml::from_str::<OldCardwireConfig>(&config_content) {
                    Ok(old_conf) => {
                        // We successfully parsed the old config
                        let mut cardwire_config = CardwireConfig::default();
                        cardwire_config.migrate_from_old(old_conf);
                        cardwire_config
                    }
                    Err(err) => {
                        error!(
                            "[CONFIG]: error while trying to parse the old config: {}",
                            err
                        );
                        warn!("[CONFIG]: overwriting with the default new config...");
                        CardwireConfig::default()
                    }
                };
                let conf_toml = toml::to_string_pretty(&cardwire_config)?;
                match write(&config_file, conf_toml) {
                    Ok(_) => {
                        info!("[CONFIG]: wrote config to {:?}", config_file);
                    }
                    Err(err) => match err.kind() {
                        ErrorKind::ReadOnlyFilesystem => {
                            warn!("[CONFIG]: cannot write to cardwire.toml, FS is RO, skipping...")
                        }
                        _ => return Err(err.into()),
                    },
                };
                return Ok(cardwire_config);
            }
            // config exist and it is not the old one
            toml::from_str::<CardwireConfig>(&config_content).map_err(|err| err.into())
        }
    }
    pub async fn save_config(&self) -> io::Result<()> {
        // ik this error management sucks
        let config_toml = toml::to_string_pretty(self).map_err(|_| io::ErrorKind::InvalidData)?;
        let path = Path::new(CONFIG_PATH).join("cardwire.toml");
        let tmp_file = format!("cardwire.toml.tmp-{}", std::process::id());
        let tmp = Path::new(CONFIG_PATH).join(tmp_file);
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(config_toml.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }
    fn migrate_from_old(&mut self, old_config: OldCardwireConfig) {
        self.global_settings.restore_gpu_states = old_config.auto_apply_gpu_state;
        self.experimental_features.advanced_nvidia_blocking = old_config.experimental_nvidia_block;
        self.global_settings.battery_switch.enabled = old_config.battery_auto_switch;
        self.global_settings.battery_switch.ac_mode = old_config.battery_auto_switch_mode;
        self.global_settings.switch_on_display = old_config.external_display_auto_switch;
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Settings {
    pub restore_gpu_states: bool,
    pub switch_on_display: bool,
    pub battery_switch: BatteryAutoSwitch,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            restore_gpu_states: true,
            switch_on_display: false,
            battery_switch: BatteryAutoSwitch::default(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct BatteryAutoSwitch {
    pub enabled: bool,
    pub ac_mode: Modes,
    pub bat_mode: Modes,
}

impl Default for BatteryAutoSwitch {
    fn default() -> Self {
        Self {
            enabled: false,
            ac_mode: Modes::Hybrid,
            bat_mode: Modes::Integrated,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct ExperimentalFeatures {
    pub advanced_nvidia_blocking: bool,
    pub fake_drm_uevent: bool,
}

impl Default for ExperimentalFeatures {
    fn default() -> Self {
        Self {
            // Opt-out for nvidia blocking, it has proven to be essential for laptops
            advanced_nvidia_blocking: true,
            // Still experimental and unstable
            fake_drm_uevent: false,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Ebpf {
    pub enabled: bool,
}

impl Default for Ebpf {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct SwitcherooControlShim {
    pub enabled: bool,
    pub cardwire_envs: bool,
    pub switcheroo_envs: bool,
}
// for users who only wants cardwire's envs
impl Default for SwitcherooControlShim {
    fn default() -> Self {
        Self {
            enabled: true,
            cardwire_envs: true,
            switcheroo_envs: true,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct InternalWhitelist {
    pub packages_managers: bool,
    pub vfio: bool,
    pub systemd: bool,
    pub nvidia_powerd: bool,
}

impl Default for InternalWhitelist {
    fn default() -> Self {
        Self {
            packages_managers: true,
            vfio: true,
            systemd: true,
            // Better than restarting the service everytime, and fix issue with smart mode
            nvidia_powerd: true,
        }
    }
}

#[derive(Deserialize, Serialize, Debug)]
struct OldCardwireConfig {
    auto_apply_gpu_state: bool,
    experimental_nvidia_block: bool,
    battery_auto_switch: bool,
    battery_auto_switch_mode: Modes,
    external_display_auto_switch: bool,
}

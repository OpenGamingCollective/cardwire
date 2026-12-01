use std::{
    io::ErrorKind,
    sync::{Arc, OnceLock},
};

use crate::{
    Result,
    interface::{DaemonContext, ZbusInterfaces, gpu::FdoResultExt},
};
use anyhow::Context;
use arc_swap::ArcSwapAny;
use cardwire_config::config::CardwireConfig;
use cardwire_core::modes::types::Modes;
use cardwire_ebpf_userspace::EbpfSettings;
use log::warn;
use tokio::sync::Mutex;
use zbus::{fdo, interface};

#[derive(Clone)]
pub struct ConfigInterface {
    config: Arc<ArcSwapAny<Arc<CardwireConfig>>>,
    config_write_lock: Arc<Mutex<()>>,
    daemon: Arc<DaemonContext>,
    zbus_interfaces: Arc<OnceLock<ZbusInterfaces>>,
}
impl ConfigInterface {
    pub fn build(
        daemon: Arc<DaemonContext>,
        zbus_interfaces: Arc<OnceLock<ZbusInterfaces>>,
    ) -> Result<ConfigInterface> {
        Ok(Self {
            config: daemon.config.clone(),
            config_write_lock: Arc::default(),
            daemon,
            zbus_interfaces,
        })
    }
}

#[interface(name = "org.opengamingcollective.cardwire.Config")]
impl ConfigInterface {
    /*
        Global Settings
    */
    #[zbus(property)]
    pub async fn restore_gpu_states(&self) -> fdo::Result<bool> {
        let config = self.config.load();
        Ok(config.global_settings.restore_gpu_states)
    }
    #[zbus(property)]
    pub async fn set_restore_gpu_states(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.global_settings.restore_gpu_states = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    #[zbus(property)]
    pub async fn switch_on_display(&self) -> fdo::Result<bool> {
        let config = self.config.load();
        Ok(config.global_settings.switch_on_display)
    }

    #[zbus(property)]
    pub async fn set_switch_on_display(&mut self, _state: bool) -> fdo::Result<()> {
        // No-Op since this feature is not stable yet
        Ok(())
    }

    /*
        Global Settings - Battery Switch TODO: move out of global thats dumb
    */

    #[zbus(property)]
    pub async fn battery_switch_enabled(&self) -> fdo::Result<bool> {
        let config = self.config.load();
        Ok(config.global_settings.battery_switch.enabled)
    }

    #[zbus(property)]
    pub async fn battery_switch_ac_mode(&self) -> fdo::Result<u32> {
        let config = self.config.load();
        Ok(config.global_settings.battery_switch.ac_mode.into())
    }

    #[zbus(property)]
    pub async fn battery_switch_bat_mode(&self) -> fdo::Result<u32> {
        let config = self.config.load();
        Ok(config.global_settings.battery_switch.bat_mode.into())
    }

    #[zbus(property)]
    pub async fn set_battery_switch_enabled(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.global_settings.battery_switch.enabled = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    #[zbus(property)]
    pub async fn set_battery_switch_ac_mode(&self, mode: u32) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        // Validate before storing so an invalid value can't poison the daemon
        let mode = Modes::try_from(mode).map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.global_settings.battery_switch.ac_mode = mode;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    #[zbus(property)]
    pub async fn set_battery_switch_bat_mode(&self, mode: u32) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        // Validate before storing so an invalid value can't poison the daemon
        let mode = Modes::try_from(mode).map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.global_settings.battery_switch.bat_mode = mode;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    /*
       Experimental Features
    */
    #[zbus(property)]
    pub async fn advanced_nvidia_blocking(&self) -> fdo::Result<bool> {
        let config = self.config.load();
        Ok(config.experimental_features.advanced_nvidia_blocking)
    }

    #[zbus(property)]
    pub async fn set_advanced_nvidia_blocking(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        let mut blocker = self.daemon.ebpf.write().await;
        // change the value in the ebpf map
        blocker
            .set_ebpf_setting(EbpfSettings::ExperimentalNvidia, state.into())
            .map_err(|e| fdo::Error::Failed(format!("failed to set nvidia block: {}", e)))?;
        // Save the config if the bpf map didnt return any error
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.experimental_features.advanced_nvidia_blocking = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    #[zbus(property)]
    pub async fn fake_drm_uevent(&self) -> fdo::Result<bool> {
        let config = self.config.load();
        Ok(config.experimental_features.advanced_nvidia_blocking)
    }

    #[zbus(property)]
    pub async fn set_fake_drm_uevent(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.experimental_features.advanced_nvidia_blocking = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    /*
       Ebpf
    */

    #[zbus(property)]
    pub async fn ebpf_enabled(&self) -> fdo::Result<bool> {
        Ok(self.config.load().ebpf.enabled)
    }

    #[zbus(property)]
    pub async fn set_ebpf_enabled(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.ebpf.enabled = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    /*
       Switcheroo
    */
    #[zbus(property)]
    pub async fn switcheroo_enabled(&self) -> fdo::Result<bool> {
        Ok(self.config.load().switcheroo.enabled)
    }
    #[zbus(property)]
    pub async fn set_switcheroo_enabled(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        let switcheroo = &self
            .zbus_interfaces
            .get()
            .context("zbus interfaces are not initialized")
            .into_fdo()?
            .switcheroo_interface;
        if state {
            switcheroo.start().await.into_fdo()?;
        } else {
            switcheroo.stop().await.into_fdo()?;
        }
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.switcheroo.enabled = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    #[zbus(property)]
    pub async fn switcheroo_cardwire_envs(&self) -> fdo::Result<bool> {
        Ok(self.config.load().switcheroo.cardwire_envs)
    }
    #[zbus(property)]
    pub async fn set_switcheroo_cardwire_envs(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.switcheroo.cardwire_envs = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    #[zbus(property)]
    pub async fn switcheroo_switcheroo_envs(&self) -> fdo::Result<bool> {
        Ok(self.config.load().switcheroo.switcheroo_envs)
    }

    #[zbus(property)]
    pub async fn set_switcheroo_switcheroo_envs(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.switcheroo.switcheroo_envs = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }

    /*
       Internal whitelist
    */
    #[zbus(property)]
    pub async fn internal_whitelist_packages_managers(&self) -> fdo::Result<bool> {
        Ok(self.config.load().internal_whitelist.packages_managers)
    }

    #[zbus(property)]
    pub async fn set_internal_whitelist_packages_managers(
        &mut self,
        state: bool,
    ) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.internal_whitelist.packages_managers = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }
    #[zbus(property)]
    pub async fn internal_whitelist_vfio(&self) -> fdo::Result<bool> {
        Ok(self.config.load().internal_whitelist.vfio)
    }

    #[zbus(property)]
    pub async fn set_internal_whitelist_vfio(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.internal_whitelist.vfio = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }
    #[zbus(property)]
    pub async fn internal_whitelist_systemd(&self) -> fdo::Result<bool> {
        Ok(self.config.load().internal_whitelist.systemd)
    }

    #[zbus(property)]
    pub async fn set_internal_whitelist_systemd(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.internal_whitelist.systemd = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }
    #[zbus(property)]
    pub async fn internal_whitelist_nvidia_powerd(&self) -> fdo::Result<bool> {
        Ok(self.config.load().internal_whitelist.nvidia_powerd)
    }

    #[zbus(property)]
    pub async fn set_internal_whitelist_nvidia_powerd(&mut self, state: bool) -> fdo::Result<()> {
        let _lock = self.config_write_lock.lock().await;
        self.config.rcu(|curr| {
            let mut new = (**curr).clone();
            new.internal_whitelist.nvidia_powerd = state;
            new
        });
        self.save_to_file().await?;
        Ok(())
    }
}
impl ConfigInterface {
    pub async fn save_to_file(&self) -> fdo::Result<()> {
        // Save to file, if the file is read-only, only warn and return OK, this happen on nixos
        // because of the immutable nature of the distribution (maybe other distros can be included)
        let config = self.config.load();
        match config.save_config().await {
            Ok(_) => Ok(()),
            Err(err) => match err.kind() {
                ErrorKind::ReadOnlyFilesystem => {
                    warn!(
                        "IO Error in save_config: {}, ignoring, system might be nix or bootc",
                        err
                    );
                    Ok(())
                }
                _ => Err(fdo::Error::Failed(err.to_string())),
            },
        }
    }
}

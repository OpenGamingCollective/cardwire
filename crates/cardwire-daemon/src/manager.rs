//! Daemon composition root: builds the shared [`DaemonContext`] and every D-Bus interface, owns
//! startup tasks and background-task futures.
use crate::{
    interface::{
        ConfigInterface, DaemonContext, DebugInterface, GpuInterface, LoggerInterface,
        ModeInterface, SmartPolicyInterface, SwitcherooInterface, ZbusInterfaces,
    },
    tasks,
    whitelist::ALLOWED_PROGRAMS,
};
use arc_swap::ArcSwap;
use cardwire_config::{
    config::CardwireConfig,
    sql::CardwireDatabase,
    state::{CardwireGpuState, CardwireModeState},
};
use cardwire_core::{
    gpu::{
        enumerator::GpuEnumerator,
        env::{EnvType, gpu_env},
    },
    modes::types::Modes,
    pci::{self, models::PciDevice},
};
use cardwire_ebpf_userspace::{EbpfBlocker, EbpfSettings};
use cardwire_smart::SmartAnalyzer;
use log::{error, info};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};
use tokio::sync::RwLock;
use zbus::{fdo, interface};

use anyhow::{Result, anyhow};

#[derive(Clone)]
pub struct DaemonManager {
    pub inner: Arc<DaemonContext>,
    pub zbus_interfaces: Arc<OnceLock<ZbusInterfaces>>,
}

impl DaemonManager {
    pub fn interfaces(&self) -> &ZbusInterfaces {
        self.zbus_interfaces
            .get()
            .expect("zbus interfaces are initialized in DaemonManager::new")
    }

    pub async fn new() -> Result<Self> {
        let user_config: CardwireConfig = CardwireConfig::build()?;
        info!("#############################################");
        info!(
            "[DAEMON] Successfully loaded cardwire.toml:\n{}",
            toml::to_string_pretty(&user_config)?
        );
        info!("#############################################");

        let user_config = Arc::new(ArcSwap::from(Arc::new(user_config)));

        let mode_state: CardwireModeState = CardwireModeState::build()?;
        let mode_state: Arc<RwLock<CardwireModeState>> = Arc::new(RwLock::new(mode_state));

        let gpu_state: CardwireGpuState = CardwireGpuState::build()?;
        let gpu_state: Arc<RwLock<CardwireGpuState>> = Arc::new(RwLock::new(gpu_state));

        let pci_devices: BTreeMap<String, PciDevice> = pci::pci_device::read_pci_devices()?;

        let gpu_enumerator = GpuEnumerator::build();
        let gpu_list = gpu_enumerator.enumerate(&pci_devices);
        let pci_list: Arc<RwLock<BTreeMap<String, PciDevice>>> = Arc::new(RwLock::new(pci_devices));

        let mut ebpf = EbpfBlocker::new()?;
        let database = CardwireDatabase::build()?;
        let smart_policy_interface = SmartPolicyInterface::build(&mut ebpf, database);
        let ebpf = Arc::new(RwLock::new(ebpf));

        let context = Arc::new(DaemonContext {
            mode_state,
            gpu_state,
            gpu_list: Arc::default(),
            config: user_config,
            ebpf,
            power_tasks: Arc::default(),
            pci_list,
            object_server: Arc::default(),
        });
        let zbus_interfaces: Arc<OnceLock<ZbusInterfaces>> = Arc::default();

        let switcheroo_interface = SwitcherooInterface::build(Arc::clone(&context));

        let mut gpu_interfaces_map: BTreeMap<usize, Arc<GpuInterface>> = BTreeMap::new();
        let gpu_count = gpu_list
            .iter()
            .filter(|(_, gpu)| gpu.is_available())
            .count();
        for (id, device) in gpu_list {
            let gpu_env = gpu_env(
                gpu_count,
                device.is_default(),
                device.is_discrete(),
                id as u32,
                device.gpu_vendor(),
                device.pci().pci_address(),
                EnvType::All,
            );
            let gpu = GpuInterface::build(
                id as u32,
                device,
                gpu_env,
                Arc::clone(&context),
                Arc::clone(&zbus_interfaces),
            )?;
            gpu_interfaces_map.insert(id, Arc::new(gpu));
        }
        *context.gpu_list.write().await = gpu_interfaces_map;

        let logger_interface = LoggerInterface::build();
        let mode_interface =
            ModeInterface::build(Arc::clone(&context), Arc::clone(&zbus_interfaces)).await?;
        let debug_interface =
            DebugInterface::build(Arc::clone(&context), Arc::clone(&zbus_interfaces))?;
        let config_interface =
            ConfigInterface::build(Arc::clone(&context), Arc::clone(&zbus_interfaces))?;

        let interfaces = ZbusInterfaces {
            mode_interface,
            config_interface,
            debug_interface,
            switcheroo_interface,
            logger_interface,
            smart_policy_interface,
        };
        if zbus_interfaces.set(interfaces).is_err() {
            return Err(anyhow!("zbus interfaces were already initialized"));
        }

        Ok(Self {
            inner: Arc::clone(&context),
            zbus_interfaces,
        })
    }

    /// Tasks that need to be run before running the daemon, like applying the mode,
    pub async fn pre_daemon_tasks(&self) -> Result<()> {
        // Whitelist cardwire pid before starting
        self.whitelist_daemon_pid().await?;

        // Set nvidia setting
        self.set_nvidia_setting().await?;
        // Fatal: the setting is already on, so an unwritable map advertises a
        // block that is never enforced
        self.interfaces()
            .debug_interface
            .sync_nvidia_inodes()
            .await?;

        // Add some programs to the whitelisted comm map
        self.whitelist_programs().await?;

        // If it's the first time cardwired is launched, we need to populate the gpu state file
        self.populate_state_file().await?;

        // This one can fail on asus laptop when switching to integrated using the kernel attribute
        if let Err(err) = self.apply_mode_at_startup(None).await {
            error!(
                "failed to apply mode at startup: {}, switching to hybrid...",
                err
            );
            self.apply_mode_at_startup(Some(Modes::Hybrid.into()))
                .await?
        };

        Ok(())
    }

    /// Whitelist the daemon pid inside the ebpf program
    async fn whitelist_daemon_pid(&self) -> Result<()> {
        // Get lock on ebpf-blocker
        let mut ebpf = self.inner.ebpf.write().await;
        // Get the process pid
        let pid = std::process::id();
        // Now insert the process's pid into the ebpf map
        ebpf.whitelist_cardwire_pid(pid).map_err(|err| err.into())
    }
    /// Set the ebpf nvidia setting state
    async fn set_nvidia_setting(&self) -> Result<()> {
        // Get lock on ebpf-blocker
        let mut ebpf = self.inner.ebpf.write().await;
        let config = self.inner.config.load();
        ebpf.set_ebpf_setting(
            EbpfSettings::ExperimentalNvidia,
            config.experimental_features.advanced_nvidia_blocking.into(),
        )
        .map_err(|err| err.into())
    }
    async fn whitelist_programs(&self) -> Result<()> {
        let mut ebpf = self.inner.ebpf.write().await;

        // Iter over the ALLOWED_PROGRAMS array and allow each comm
        for comm in ALLOWED_PROGRAMS {
            ebpf.allow_comm(comm)?;
        }
        Ok(())
    }
    async fn populate_state_file(&self) -> Result<()> {
        let gpus_list = self.inner.gpu_list.read().await;
        let mut state = self.inner.gpu_state.write().await;
        let default: bool = state.is_default_state();
        if default {
            for gpu in gpus_list.values() {
                state.save_state(&gpu.device, false).await?;
            }
        }
        Ok(())
    }
    async fn apply_mode_at_startup(&self, mode_arg: Option<u32>) -> Result<()> {
        // If a mode is supplied as arg, use it, else read the internal state (from file)
        let mode_to_apply = match mode_arg {
            Some(mode) => mode,
            None => {
                let mode_lock = self.inner.mode_state.read().await;
                Modes::into(mode_lock.mode())
            }
        };
        let mode = Modes::try_from(mode_to_apply)
            .map_err(|err| anyhow!("could not parse mode {}: {:?}", err, mode_arg))?;
        // On first attempt: don't save (already persisted)
        // On fallback: persist so the broken mode isn't retried on every boot
        let save = mode_arg.is_some();
        self.interfaces()
            .mode_interface
            .internal_set_mode(mode, save)
            .await
    }
    pub fn battery_switch_future(&self) -> impl Future<Output = Result<(), zbus::Error>> + 'static {
        let config = self.inner.config.clone();
        let mode_interface = self.interfaces().mode_interface.clone();
        async move {
            let res = tasks::watch_battery_status(config, mode_interface).await;
            if let Err(ref e) = res {
                error!("battery_sewitch task failed: {}", e);
            }
            res
        }
    }
    pub fn monitor_udev_future(&self) -> impl Future<Output = Result<(), zbus::Error>> + 'static {
        let debug_int = self.interfaces().debug_interface.clone();
        async move {
            let res = tasks::monitor_pci_changes(debug_int).await;
            if let Err(ref e) = res {
                error!("monitor_udev task failed: {}", e);
            }
            res
        }
    }
    pub fn run_analyzer(&self) -> impl Future<Output = cardwire_smart::Result<()>> + 'static {
        let ebpf = Arc::clone(&self.inner.ebpf);
        let db_cache = self
            .interfaces()
            .smart_policy_interface
            .database
            .cache
            .clone();
        let tx = self.interfaces().smart_policy_interface.database.tx.clone();

        let _new_app_signal = Arc::clone(&self.interfaces().smart_policy_interface.new_app_signal);

        async move {
            let cardwire_analyzer =
                SmartAnalyzer::build(ebpf, db_cache, tx)
                    .await
                    .map_err(|err| {
                        error!("Failed to build CardwireAnalyzer: {}", err);
                        err
                    })?;
            let res = cardwire_analyzer.run().await;
            if let Err(ref e) = res {
                error!("CardwireAnalyzer task failed: {}", e);
            }
            res
        }
    }
}

#[interface(name = "org.opengamingcollective.cardwire.Manager")]
// simple dbus to check if the daemon is alive
impl DaemonManager {
    pub async fn status(&self) -> fdo::Result<()> {
        Ok(())
    }
}

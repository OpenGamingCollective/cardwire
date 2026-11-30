//! Shared daemon state passed to interface constructors.
use crate::{
    Result,
    interface::{
        ConfigInterface, DebugInterface, GpuInterface, LoggerInterface, ModeInterface,
        SmartPolicyInterface, SwitcherooInterface,
    },
};
use arc_swap::ArcSwapAny;
use cardwire_config::{
    config::CardwireConfig,
    state::{CardwireGpuState, CardwireModeState},
};
use cardwire_core::pci::models::PciDevice;
use cardwire_ebpf_userspace::EbpfBlocker;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};
use tokio::{sync::RwLock, task};

#[derive(Clone)]
pub struct DaemonContext {
    pub mode_state: Arc<RwLock<CardwireModeState>>,
    pub gpu_state: Arc<RwLock<CardwireGpuState>>,
    pub gpu_list: Arc<RwLock<BTreeMap<usize, Arc<GpuInterface>>>>,
    pub config: Arc<ArcSwapAny<Arc<CardwireConfig>>>,
    pub ebpf: Arc<RwLock<EbpfBlocker>>,
    pub power_tasks: Arc<RwLock<BTreeMap<usize, task::JoinHandle<Result<()>>>>>,
    pub pci_list: Arc<RwLock<BTreeMap<String, PciDevice>>>,
    pub object_server: Arc<OnceLock<zbus::ObjectServer>>,
}

#[derive(Clone)]
pub struct ZbusInterfaces {
    pub mode_interface: ModeInterface,
    pub config_interface: ConfigInterface,
    pub debug_interface: DebugInterface,
    pub switcheroo_interface: SwitcherooInterface,
    pub logger_interface: LoggerInterface,
    pub smart_policy_interface: SmartPolicyInterface,
}

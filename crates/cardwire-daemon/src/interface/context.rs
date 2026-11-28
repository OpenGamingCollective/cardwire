//! Shared daemon state passed to interface constructors.
use crate::{Result, interface::GpuInterface};
use arc_swap::ArcSwapAny;
use cardwire_config::{
    config::CardwireConfig,
    state::{CardwireGpuState, CardwireModeState},
};
use cardwire_core::pci::models::PciDevice;
use cardwire_ebpf_userspace::EbpfBlocker;
use std::{collections::BTreeMap, sync::Arc};
use tokio::{sync::RwLock, task};

#[derive(Clone)]
pub struct DaemonContext {
    pub mode_state: Arc<RwLock<CardwireModeState>>,
    pub gpu_state: Arc<RwLock<CardwireGpuState>>,
    pub gpu_list: Arc<RwLock<BTreeMap<usize, Arc<GpuInterface>>>>,
    pub config: Arc<ArcSwapAny<Arc<CardwireConfig>>>,
    pub blocker: Arc<RwLock<EbpfBlocker>>,
    pub power_tasks: Arc<RwLock<BTreeMap<usize, task::JoinHandle<Result<()>>>>>,
    pub pci_list: Arc<RwLock<BTreeMap<String, PciDevice>>>,
}

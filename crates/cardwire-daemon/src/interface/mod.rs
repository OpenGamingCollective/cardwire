mod config;
mod context;
mod debug;
mod gpu;
mod logger;
mod mode;
mod smart;
mod switcheroo;

pub use config::ConfigInterface;
pub use context::{DaemonContext, ZbusInterfaces};
pub use debug::DebugInterface;
pub use gpu::{GpuInterface, GpuInterfaceSignals};
#[allow(unused)]
pub use logger::{LogEntry, LoggerInterface, LoggerInterfaceSignals};
pub use mode::ModeInterface;
pub use smart::SmartPolicyInterface;
pub use switcheroo::{SwitcherooInterface, spawn_switcheroo_dbus};

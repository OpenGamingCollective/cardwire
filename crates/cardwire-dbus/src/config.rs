use cardwire_core::modes::types::Modes;
use zbus::{Result, proxy};

#[proxy(
    default_service = "org.opengamingcollective.cardwire",
    default_path = "/org/opengamingcollective/cardwire",
    interface = "org.opengamingcollective.cardwire.Config"
)]
pub trait CardwireConfig {
    #[zbus(property)]
    fn restore_gpu_states(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_restore_gpu_states(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn switch_on_display(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_switch_on_display(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn battery_switch_enabled(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_battery_switch_enabled(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn battery_switch_ac_mode(&self) -> Result<Modes>;
    #[zbus(property)]
    fn set_battery_switch_ac_mode(&self, mode: Modes) -> Result<()>;

    #[zbus(property)]
    fn battery_switch_bat_mode(&self) -> Result<Modes>;
    #[zbus(property)]
    fn set_battery_switch_bat_mode(&self, mode: Modes) -> Result<()>;

    #[zbus(property)]
    fn advanced_nvidia_blocking(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_advanced_nvidia_blocking(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn fake_drm_uevent(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_fake_drm_uevent(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn ebpf_enabled(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_ebpf_enabled(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn switcheroo_enabled(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_switcheroo_enabled(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn switcheroo_cardwire_envs(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_switcheroo_cardwire_envs(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn switcheroo_switcheroo_envs(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_switcheroo_switcheroo_envs(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn internal_whitelist_packages_managers(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_internal_whitelist_packages_managers(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn internal_whitelist_vfio(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_internal_whitelist_vfio(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn internal_whitelist_systemd(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_internal_whitelist_systemd(&self, state: bool) -> Result<()>;

    #[zbus(property)]
    fn internal_whitelist_nvidia_powerd(&self) -> Result<bool>;
    #[zbus(property)]
    fn set_internal_whitelist_nvidia_powerd(&self, state: bool) -> Result<()>;
}

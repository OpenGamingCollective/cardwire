use std::{collections::HashMap, sync::Arc};

use arc_swap::ArcSwapOption;

use cardwire_core::{
    gpu::env::{EnvType, gpu_env},
    modes::types::Modes,
};
use futures::{StreamExt, stream};
use log::{info, warn};
use tokio::sync::Mutex;
use zbus::{Connection, OwnedVariant, Str, Variant, interface, object_server::SignalEmitter};

use crate::interface::{DaemonContext, GpuInterface};

const SWITCHEROO_NAME: &str = "net.hadess.SwitcherooControl";
const SWITCHEROO_PATH: &str = "/net/hadess/SwitcherooControl";

#[derive(Clone)]
pub struct SwitcherooInterface {
    connection: Arc<Mutex<Option<Connection>>>,
    signal_emitter: Arc<ArcSwapOption<SignalEmitter<'static>>>,
    pub daemon: Arc<DaemonContext>,
}
impl SwitcherooInterface {
    pub fn build(daemon: Arc<DaemonContext>) -> Self {
        Self {
            connection: Arc::default(),
            signal_emitter: Arc::default(),
            daemon,
        }
    }

    pub async fn start(&self) -> anyhow::Result<()> {
        let mut dbus = self.connection.lock().await;
        if dbus.is_some() {
            return Ok(());
        }
        let conn = zbus::connection::Builder::system()
            .name(SWITCHEROO_NAME)
            .serve_at(SWITCHEROO_PATH, self.clone())
            .replace_existing_names(true)
            .build()
            .await?;

        match conn
            .object_server()
            .interface::<_, SwitcherooInterface>(SWITCHEROO_PATH)
            .await
        {
            Ok(iface_ref) => self
                .signal_emitter
                .store(Some(Arc::new(iface_ref.signal_emitter().to_owned()))),
            Err(e) => warn!("[DAEMON] Failed to get the Switcheroo shim interface ({e})d"),
        }

        *dbus = Some(conn);
        info!("[DAEMON] Switcheroo DBus shim started successfully");
        Ok(())
    }

    pub async fn stop(&self) -> anyhow::Result<()> {
        let mut dbus = self.connection.lock().await;
        let Some(conn) = dbus.take() else {
            return Ok(());
        };
        self.signal_emitter.store(None);
        if let Err(e) = conn
            .object_server()
            .remove::<SwitcherooInterface, _>(SWITCHEROO_PATH)
            .await
        {
            warn!("[DAEMON] Failed to remove the Switcheroo shim interface: {e}");
        }
        conn.release_name(SWITCHEROO_NAME).await?;
        conn.graceful_shutdown().await;
        info!("[DAEMON] Switcheroo DBus shim stopped");
        Ok(())
    }

    /// Emit a PropertiesChanged signal on gpu change
    pub async fn emit_gpu_list_changed(&self) {
        let Some(emitter) = self.signal_emitter.load_full() else {
            return;
        };

        let (has_dual_gpu, num_gpus, gpus) = {
            (
                self.internal_has_dual_gpus().await,
                self.internal_num_gpus().await,
                self.internal_gpus().await,
            )
        };

        let mut changed: HashMap<&str, OwnedVariant> = HashMap::new();
        changed.insert("HasDualGpu", OwnedVariant::from(has_dual_gpu));
        changed.insert("NumGPUs", OwnedVariant::from(num_gpus));
        let gpus_value = match OwnedVariant::try_from(Variant::from(gpus)) {
            Ok(value) => value,
            Err(err) => {
                warn!("could not build switcheroo GPUs payload: {err}");
                return;
            }
        };
        changed.insert("GPUs", gpus_value);

        let body = ("net.hadess.SwitcherooControl", changed, Vec::<&str>::new());
        if let Err(err) = emitter
            .emit(
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &body,
            )
            .await
        {
            warn!("failed to emit switcheroo PropertiesChanged: {err}");
        }
    }

    /// true if exactly two GPUs are visible, see has_dual_gpu()
    async fn internal_has_dual_gpus(&self) -> bool {
        self.internal_num_gpus().await == 2
    }

    /// number of visible GPUs, see num_gpus()
    async fn internal_num_gpus(&self) -> u32 {
        self.internal_gpus().await.len() as u32
    }

    /// Build the GPUs map from a gpu list and a mode, see gpus()
    async fn internal_gpus(&self) -> Vec<HashMap<&'static str, OwnedVariant>> {
        let mode = { self.daemon.mode_state.read().await.mode() };
        let gpu_list = self.daemon.gpu_list.read().await;

        let should_keep = async |gpu: &Arc<GpuInterface>| -> bool {
            if gpu.device.is_available() && !gpu.block().await.unwrap_or(true) {
                return true;
            }
            if gpu.device.is_available() && mode == Modes::Smart {
                return true;
            }
            false
        };

        let mut vec: Vec<HashMap<&str, OwnedVariant>> = Vec::new();
        let kept_gpus: Vec<Arc<GpuInterface>> = stream::iter(gpu_list.values().cloned())
            .filter(|gpu| {
                let gpu = gpu.clone();
                async move { should_keep(&gpu).await }
            })
            .collect()
            .await;
        let gpu_count = kept_gpus.len();

        for gpu in kept_gpus {
            let mut dict = HashMap::new();

            // The name (s)
            let name_str = Str::from(gpu.device.name());
            dict.insert("Name", OwnedVariant::from(name_str));
            // Env Vars
            let env_vars = gpu_env(
                gpu_count,
                gpu.device.is_default(),
                gpu.device.is_discrete(),
                gpu.id,
                gpu.device.gpu_vendor(),
                gpu.device.pci().pci_address(),
                self.env_type(),
            );

            let env_val = Variant::from(env_vars);
            match OwnedVariant::try_from(env_val) {
                Ok(value) => {
                    dict.insert("Environment", value);
                }
                Err(err) => {
                    warn!(
                        "could not convert switcheroo environment for {}: {err}",
                        gpu.device.name()
                    );
                    continue;
                }
            }
            // "Default" (b)
            dict.insert("Default", OwnedVariant::from(gpu.device.is_default()));
            // "Discrete" (b)
            dict.insert("Discrete", OwnedVariant::from(gpu.device.is_discrete()));

            vec.push(dict);
        }
        vec
    }

    fn env_type(&self) -> EnvType {
        let switcheroo_config = self.daemon.config.load().switcheroo.clone();
        if switcheroo_config.cardwire_envs && switcheroo_config.switcheroo_envs {
            EnvType::All
        } else if switcheroo_config.cardwire_envs && !switcheroo_config.switcheroo_envs {
            EnvType::Cardwire
        } else if !switcheroo_config.cardwire_envs && switcheroo_config.switcheroo_envs {
            EnvType::Switcheroo
        } else {
            // If they are both false we stil give All, if the user does not want ENVs at all they can just disable switcheroo
            EnvType::All
        }
    }
}

#[interface(name = "net.hadess.SwitcherooControl")]
impl SwitcherooInterface {
    #[zbus(property, name = "HasDualGpu")]
    pub async fn has_dual_gpu(&self) -> bool {
        self.internal_has_dual_gpus().await
    }

    #[zbus(property, name = "NumGPUs")]
    pub async fn num_gpus(&self) -> u32 {
        self.internal_num_gpus().await
    }

    #[zbus(property, name = "GPUs")]
    pub async fn gpus(&self) -> Vec<HashMap<&'static str, OwnedVariant>> {
        self.internal_gpus().await
    }
}

//! entry point of cardwired
mod interface;
mod manager;
mod tasks;
pub mod whitelist;

use anyhow::Result;

use crate::{interface::spawn_switcheroo_dbus, manager::DaemonManager, tasks::watch_power_state};
use env_logger::Env;
use log::info;
use std::{future::pending, sync::Arc};
use tokio::task;
use zbus::connection;

#[tokio::main]
async fn main() -> Result<()> {
    // log
    // zbus logs every incoming D-Bus call at info level, with the whole message
    env_logger::Builder::from_env(Env::default().default_filter_or("info,zbus=warn"))
        .format_target(false)
        .format_timestamp(None)
        .init();

    info!("[DAEMON] Starting the cardwire daemon...");

    // Build the DaemonManager, it mostly consists of reading config files and setting up Arc and
    // RwLocks
    let mut daemon = DaemonManager::new().await?;

    daemon.pre_daemon_tasks().await?;

    // Now connect to the system dbus
    let conn_builder = connection::Builder::system();
    let conn = conn_builder
        .name("org.opengamingcollective.cardwire")
        .serve_at("/org/opengamingcollective/cardwire", daemon.clone())
        .serve_at(
            "/org/opengamingcollective/cardwire",
            zbus::fdo::ObjectManager,
        )
        .replace_existing_names(false)
        .allow_name_replacements(false)
        .build()
        .await?;

    if daemon.inner.config.load().switcheroo.enabled {
        spawn_switcheroo_dbus(&daemon).await?;
    }

    let object_server: &zbus::ObjectServer = conn.object_server();
    spawn_dbus_api(object_server, &mut daemon).await?;
    // Spawn background tasks
    // Give the Mode interface its signal emitter so automatic transitions (which bypass the
    // D-Bus property setter) can notify clients.
    match object_server
        .interface::<_, crate::interface::ModeInterface>("/org/opengamingcollective/cardwire")
        .await
    {
        Ok(mode_ref) => {
            daemon
                .interfaces()
                .mode_interface
                .signal_emitter
                .get_or_init(|| mode_ref.signal_emitter().to_owned());
        }
        Err(e) => {
            log::warn!(
                "Failed to get the Mode interface ({e}); mode change notifications will not be emitted"
            );
        }
    }
    task::spawn(daemon.battery_switch_future());
    task::spawn(daemon.monitor_udev_future());
    task::spawn(daemon.run_analyzer());
    info!("Daemon started succesfully");
    pending::<()>().await;
    Ok(())
}

async fn spawn_dbus_api(
    object_server: &zbus::ObjectServer,
    daemon: &mut DaemonManager,
) -> Result<()> {
    let path = "/org/opengamingcollective/cardwire";

    let gpu_interfaces = daemon.inner.gpu_list.read().await;
    // cardwire.Config
    object_server
        .at(path, daemon.interfaces().config_interface.clone())
        .await?;
    // cardwire.Gpu
    let mut power_tasks = daemon.inner.power_tasks.write().await;
    for (id, gpu_interface) in gpu_interfaces.iter() {
        let path = format!("/org/opengamingcollective/cardwire/Gpu/{}", id);
        object_server
            .at(path.clone(), gpu_interface.as_ref().clone())
            .await?;
        let gpu_ref = object_server
            .interface::<_, crate::interface::GpuInterface>(path)
            .await?;
        gpu_interface
            .signal_emitter
            .get_or_init(|| gpu_ref.signal_emitter().to_owned());
        // spawn power state watcher only for available GPUs
        if gpu_interface.device.is_available() {
            let handle = task::spawn(watch_power_state(Arc::clone(gpu_interface), gpu_ref));
            power_tasks.insert(*id, handle);
        }
    }

    // cardwire.Mode
    object_server
        .at(path, daemon.interfaces().mode_interface.clone())
        .await?;
    // Cardwire logger
    object_server
        .at(path, daemon.interfaces().logger_interface.clone())
        .await?;
    match object_server
        .interface::<_, crate::interface::LoggerInterface>(path)
        .await
    {
        Ok(logger_ref) => {
            daemon
                .interfaces()
                .logger_interface
                .signal_emitter
                .get_or_init(|| logger_ref.signal_emitter().to_owned());
        }
        Err(e) => {
            log::warn!(
                "Failed to get the Logger interface ({e}); logger notifications will not be emitted"
            );
        }
    }

    // Cardwire Smart Policy
    object_server
        .at(path, daemon.interfaces().smart_policy_interface.clone())
        .await?;
    match object_server
        .interface::<_, crate::interface::SmartPolicyInterface>(path)
        .await
    {
        Ok(smart_ref) => {
            daemon
                .interfaces()
                .smart_policy_interface
                .new_app_signal
                .get_or_init(|| smart_ref.signal_emitter().to_owned());
        }
        Err(e) => {
            log::warn!(
                "Failed to get the Smart Policy interface ({e}); New App notifications will not be emitted"
            );
        }
    }

    drop(power_tasks);
    // drop gpu list to prevent deadlock
    drop(gpu_interfaces);
    // give the server to the debug interface
    daemon
        .inner
        .object_server
        .get_or_init(|| object_server.to_owned());
    // cardwire.Debug
    object_server
        .at(path, daemon.interfaces().debug_interface.clone())
        .await?;
    Ok(())
}

//! main lib code of cardwire-ebpf
mod errors;

use std::{fs, path::Path, sync::Arc};

pub use crate::errors::{CardwireEbpfError, CardwireEbpfResult};
use aya::{
    Btf, Ebpf, maps::{Array, HashMap, MapError, RingBuf}, programs::{Lsm, TracePoint}, util::KernelVersion
};
use aya_log::EbpfLogger;
use log::{Log, error, info, warn};
use tokio::{
    io::{Interest, unix::AsyncFd}, sync::RwLock
};

pub enum EbpfSettings {
    ExperimentalNvidia,
}

pub struct EbpfBlocker {
    ebpf: Ebpf,
    pub pid_map: Arc<RwLock<HashMap<aya::maps::MapData, u32, u32>>>,
    pub forced_map: Arc<RwLock<HashMap<aya::maps::MapData, u32, u32>>>,
    pushed_exp_inodes: Vec<InodeKey>,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct InodeState {
    pub gpu_id: u32,
    pub blocked: u8,
    pub _padding: [u8; 3], // 8-byte alignment
}
unsafe impl aya::Pod for InodeState {}

/// Layout must stay identical to the eBPF side's InodeKey, the kernel hashes
/// the raw key bytes so any drift turns every lookup into a silent miss
#[repr(C, align(8))]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct InodeKey {
    /// Entry name (dentry d_name / dirent d_name), zero-padded to 64 bytes
    pub name: [u8; 64],
    pub ino: u64,
}
unsafe impl aya::Pod for InodeKey {}

impl InodeKey {
    /// Build a key from an entry's name and inode number
    ///
    /// The name is truncated to 63 bytes: the eBPF side reads names through
    /// bpf_probe_read_*_str, which reserves the last byte for a NUL
    pub fn new(name: &str, ino: u64) -> Self {
        let mut key = Self {
            name: [0u8; 64],
            ino,
        };

        let len = name.len().min(63);
        key.name[..len].copy_from_slice(&name.as_bytes()[..len]);
        if name.len() > 63 {
            warn!(
                "inode key name {} is longer than 63 bytes, truncating",
                name
            );
        }

        key
    }
}

impl EbpfBlocker {
    pub fn new() -> CardwireEbpfResult<Self> {
        // quit if bpf is not enabled
        if !Self::is_bpf_enabled() {
            return Err(CardwireEbpfError::LSMNotEnabled);
        }
        // load the program from the .o
        let mut ebpf = aya::Ebpf::load(aya::include_bytes_aligned!(concat!(
            env!("OUT_DIR"),
            "/cardwire-ebpf"
        )))
        .map_err(|err| CardwireEbpfError::EbpfLoadError(err.to_string()))?;

        let btf = Btf::from_sys_fs().map_err(CardwireEbpfError::aya)?;

        // known unwrap
        let current_kernel = KernelVersion::current().unwrap();

        // Pre 7.4 has inode as first argument, while post 7.4 has idmap as the first arg and inode
        // as second we have to make two separete hooks for now, this is a quick patch
        // because 7.4 release is in 4 day
        let inode_perm_hook = if current_kernel >= KernelVersion::new(7, 4, 0) {
            "inode_permission"
        } else {
            "inode_permission_no_idmap"
        };

        let lsm_load_list: [&str; 3] = ["file_open", inode_perm_hook, "inode_getattr"];
        for entity in lsm_load_list {
            let program: &mut Lsm = ebpf
                .program_mut(entity)
                .ok_or_else(|| CardwireEbpfError::missing_lsm(entity))?
                .try_into()
                .map_err(CardwireEbpfError::aya)?;

            let hook_name = if entity.contains("inode_permission") {
                "inode_permission"
            } else {
                entity
            };

            program
                .load(hook_name, &btf)
                .map_err(CardwireEbpfError::aya)?;
            program.attach().map_err(CardwireEbpfError::aya)?;
        }

        let exec_program: &mut TracePoint = ebpf
            .program_mut("tracepoint_sched_process_exec")
            .ok_or_else(|| CardwireEbpfError::missing_lsm("tracepoint_sched_process_exec"))?
            .try_into()
            .map_err(CardwireEbpfError::aya)?;
        exec_program.load().map_err(CardwireEbpfError::aya)?;
        exec_program
            .attach("sched", "sched_process_exec")
            .map_err(CardwireEbpfError::aya)?;

        let close_program: &mut TracePoint = ebpf
            .program_mut("tracepoint_sched_process_exit")
            .ok_or_else(|| CardwireEbpfError::missing_lsm("tracepoint_sched_process_exit"))?
            .try_into()
            .map_err(CardwireEbpfError::aya)?;
        close_program.load().map_err(CardwireEbpfError::aya)?;
        close_program
            .attach("sched", "sched_process_exit")
            .map_err(CardwireEbpfError::aya)?;

        /*
           This part can get rejected by the kernel if the lockdown is enabled, we warn but we do not exit carwired, it will just run in a weakened state
           sys_exit_getdents64 re-write userspace memory to hide an entry (file/folder), it can be rejected
           Only load sys_enter_getdents64 (syscall that will populate the CW_DIRENT MAP) if sys_exit_getdents64 doesnt fail, else the map will overflow
        */

        let mut did_sys_exit_getdents64_success = false;

        let cardwire_sys_exit_getdents64: &mut TracePoint = ebpf
            .program_mut("tracepoint_exit_getdents64")
            .ok_or_else(|| CardwireEbpfError::missing_lsm("tracepoint_exit_getdents64"))?
            .try_into()
            .map_err(CardwireEbpfError::aya)?;

        // Try to load the program into the kernel, if success attach it, else just warn the user
        match cardwire_sys_exit_getdents64
            .load()
            .map_err(CardwireEbpfError::aya)
        {
            Ok(_) => {
                // The flag gates sys_enter_getdents64, which would otherwise
                // fill CW_DIRENT with no exit hook to drain it: only raise it
                // once the exit hook is actually attached
                match cardwire_sys_exit_getdents64
                    .attach("syscalls", "sys_exit_getdents64")
                    .map_err(CardwireEbpfError::aya)
                {
                    Ok(_) => did_sys_exit_getdents64_success = true,
                    Err(err) => {
                        warn!("Failed to attach sys_exit_getdents64: {}", err);
                        warn!("falling back to a weakened cardwired...");
                    }
                }
            }
            Err(err) => {
                // If we cannot load the program, it usually mean the kernel lockdown is enabled
                let lockdown = is_lockdown_enabled();
                warn!(
                    "Failed to load sys_exit_getdents64. Lockdown status: {}",
                    lockdown
                );
                warn!("{}", err);
                warn!("falling back to a weakened cardwired...");
            }
        };

        // Now we try to load sys_enter_getdents64

        let cardwire_sys_enter_getdents64: &mut TracePoint = ebpf
            .program_mut("tracepoint_enter_getdents64")
            .ok_or_else(|| CardwireEbpfError::missing_lsm("tracepoint_enter_getdents64"))?
            .try_into()
            .map_err(CardwireEbpfError::aya)?;

        if did_sys_exit_getdents64_success {
            match cardwire_sys_enter_getdents64
                .load()
                .map_err(CardwireEbpfError::aya)
            {
                Ok(_) => {
                    match cardwire_sys_enter_getdents64
                        .attach("syscalls", "sys_enter_getdents64")
                        .map_err(CardwireEbpfError::aya)
                    {
                        Ok(_) => {}
                        Err(err) => {
                            warn!("Failed to attach sys_enter_getdents64: {}", err);
                            warn!("falling back to a weakened cardwired...");
                        }
                    }
                }
                Err(err) => {
                    let lockdown = is_lockdown_enabled();
                    warn!(
                        "Failed to load sys_enter_getdents64. Lockdown status: {}",
                        lockdown
                    );
                    warn!("{}", err);
                    warn!("falling back to a weakened cardwired...");
                }
            };
        }

        let pid_map = Self::get_pid_map(&mut ebpf)?;
        let forced_map = Self::get_forced_pid_map(&mut ebpf)?;

        let pid_map = Arc::new(RwLock::new(pid_map));
        let forced_map = Arc::new(RwLock::new(forced_map));

        Ok(Self {
            ebpf,
            pid_map,
            forced_map,
            pushed_exp_inodes: Vec::new(),
        })
    }

    /// whitelist cardwire's pid to prevent self-locking in ebpf
    pub fn whitelist_cardwire_pid(&mut self, pid: u32) -> CardwireEbpfResult<()> {
        let mut array_map: Array<_, u32> = Array::try_from(
            self.ebpf
                .map_mut("CW_DAEMON_PID")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_DAEMON_PID"))?,
        )
        .map_err(CardwireEbpfError::aya)?;
        info!("inserting: {} into map", pid);
        array_map.set(0, pid, 0).map_err(CardwireEbpfError::aya)?;
        Ok(())
    }

    /*
       Checks if bpf/lsm is enabled in the kernel
    */
    fn is_bpf_enabled() -> bool {
        match std::fs::read_to_string("/sys/kernel/security/lsm") {
            Ok(lsm) => lsm.contains("bpf"),
            Err(_) => false,
        }
    }

    /// Block a file, value is the associated GPU id
    pub fn block_inode(&mut self, key: InodeKey, gpu_id: u32) -> CardwireEbpfResult<()> {
        let mut inode_map: HashMap<_, InodeKey, InodeState> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_BLOCKED_INO")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_BLOCKED_INO"))?,
        )
        .map_err(CardwireEbpfError::aya)?;
        inode_map
            .insert(
                key,
                InodeState {
                    gpu_id,
                    blocked: 1,
                    _padding: [0; 3],
                },
                0,
            )
            .map_err(CardwireEbpfError::aya)?;
        Ok(())
    }

    pub fn unblock_inode(&mut self, key: InodeKey, gpu_id: u32) -> CardwireEbpfResult<()> {
        let mut inode_map: HashMap<_, InodeKey, InodeState> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_BLOCKED_INO")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_BLOCKED_INO"))?,
        )
        .map_err(CardwireEbpfError::aya)?;
        // Keep the inode in the map for tracking, but set blocked to 0
        inode_map
            .insert(
                key,
                InodeState {
                    gpu_id,
                    blocked: 0,
                    _padding: [0; 3],
                },
                0,
            )
            .map_err(CardwireEbpfError::aya)?;
        Ok(())
    }

    /// Drop a file from the map entirely, a missing key is not an error
    pub fn remove_inode(&mut self, key: InodeKey) -> CardwireEbpfResult<()> {
        let mut inode_map: HashMap<_, InodeKey, InodeState> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_BLOCKED_INO")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_BLOCKED_INO"))?,
        )
        .map_err(CardwireEbpfError::aya)?;

        match inode_map.remove(&key) {
            Ok(()) | Err(MapError::KeyNotFound) => Ok(()),
            Err(err) => Err(CardwireEbpfError::aya(err)),
        }
    }

    pub fn is_inode_blocked(&self, key: InodeKey, gpu_id: u32) -> CardwireEbpfResult<bool> {
        let inode_map: HashMap<_, InodeKey, InodeState> = HashMap::try_from(
            self.ebpf
                .map("CW_BLOCKED_INO")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_BLOCKED_INO"))?,
        )
        .map_err(CardwireEbpfError::aya)?;

        match inode_map.get(&key, 0) {
            Ok(state) => Ok(state.gpu_id == gpu_id && state.blocked == 1),
            Err(MapError::KeyNotFound) => Ok(false),
            Err(err) => Err(CardwireEbpfError::aya(err)),
        }
    }

    pub fn block_exp_inode(&mut self, key: InodeKey, value: u32) -> CardwireEbpfResult<()> {
        // Also insert hardcoded values for now
        let mut inode_map: HashMap<_, InodeKey, u32> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_EXP_BLK_INO")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_EXP_BLK_INO"))?,
        )
        .map_err(CardwireEbpfError::aya)?;
        inode_map
            .insert(key, value, 0)
            .map_err(CardwireEbpfError::aya)?;
        Ok(())
    }

    pub fn remove_exp_inode(&mut self, key: InodeKey) -> CardwireEbpfResult<()> {
        let mut inode_map: HashMap<_, InodeKey, u32> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_EXP_BLK_INO")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_EXP_BLK_INO"))?,
        )
        .map_err(CardwireEbpfError::aya)?;

        match inode_map.remove(&key) {
            Ok(()) | Err(MapError::KeyNotFound) => Ok(()),
            Err(err) => Err(CardwireEbpfError::aya(err)),
        }
    }

    /// `pushed_exp_inodes` mirrors what we put in `CW_EXP_BLK_INO`, so it is only
    /// ever updated once the kernel agrees. Dropping a key from it before the
    /// removal succeeds would leave an entry nothing can name afterwards, and it
    /// would stay blocked until the daemon restarts
    pub fn clear_exp_inodes(&mut self) -> CardwireEbpfResult<()> {
        while let Some(key) = self.pushed_exp_inodes.last().copied() {
            self.remove_exp_inode(key)?;
            self.pushed_exp_inodes.pop();
        }
        Ok(())
    }

    pub fn sync_exp_inodes(&mut self, keys: Vec<InodeKey>, gpu_id: u32) -> CardwireEbpfResult<()> {
        let stale: Vec<InodeKey> = self
            .pushed_exp_inodes
            .iter()
            .copied()
            .filter(|key| !keys.contains(key))
            .collect();

        for key in stale {
            self.remove_exp_inode(key)?;
            self.pushed_exp_inodes.retain(|tracked| *tracked != key);
        }

        for key in keys {
            self.block_exp_inode(key, gpu_id)?;
            if !self.pushed_exp_inodes.contains(&key) {
                self.pushed_exp_inodes.push(key);
            }
        }

        Ok(())
    }

    pub fn set_ebpf_setting(&mut self, setting: EbpfSettings, value: u8) -> CardwireEbpfResult<()> {
        let key: u8 = match setting {
            EbpfSettings::ExperimentalNvidia => 0,
        };
        let mut setting_map: HashMap<_, u8, u8> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_SETTINGS")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_SETTINGS"))?,
        )
        .map_err(CardwireEbpfError::aya)?;
        setting_map
            .insert(key, value, 0)
            .map_err(CardwireEbpfError::aya)
    }

    /// Turn a comm string into a 16-byte key with a guaranteed terminating NUL
    pub fn comm_to_key(comm: &str) -> [u8; 16] {
        let mut key = [0u8; 16];
        let bytes = comm.as_bytes();
        let len = bytes.len().min(15);
        key[..len].copy_from_slice(&bytes[..len]);
        key
    }

    pub fn allow_comm(&mut self, comm: &str) -> CardwireEbpfResult<()> {
        let comm = Self::comm_to_key(comm);
        let mut allowed_comm_map: HashMap<_, [u8; 16], u8> = HashMap::try_from(
            self.ebpf
                .map_mut("CW_ALLOWED_COMM")
                .ok_or_else(|| CardwireEbpfError::missing_map("CW_ALLOWED_COMM"))?,
        )
        .map_err(CardwireEbpfError::aya)?;
        allowed_comm_map
            .insert(comm, 0, 0)
            .map_err(CardwireEbpfError::aya)
    }

    /// take the CW_EXEC_EVENTS RingBuf map from the blocker
    pub fn get_exec_ring(&mut self) -> CardwireEbpfResult<RingBuf<aya::maps::MapData>> {
        let map_str = "CW_EXEC_EVENTS";
        let map = match self.ebpf.take_map(map_str) {
            Some(map) => map,
            None => {
                error!("error while trying to take map {}", map_str);
                return Err(CardwireEbpfError::MissingMap {
                    name: map_str.to_string(),
                });
            }
        };
        let ring_buf: RingBuf<aya::maps::MapData> = match RingBuf::try_from(map) {
            Ok(ringbuf) => ringbuf,
            Err(err) => {
                error!("error while trying to get the exec ring_buf");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        Ok(ring_buf)
    }

    /// take the CW_REPORT_EVENTS RingBuf map from the blocker
    pub fn get_report_ring(&mut self) -> CardwireEbpfResult<RingBuf<aya::maps::MapData>> {
        let map_str = "CW_REPORT_EVENTS";
        let map = match self.ebpf.take_map(map_str) {
            Some(map) => map,
            None => {
                error!("error while trying to take map {}", map_str);
                return Err(CardwireEbpfError::MissingMap {
                    name: map_str.to_string(),
                });
            }
        };
        let ring_buf: RingBuf<aya::maps::MapData> = match RingBuf::try_from(map) {
            Ok(ringbuf) => ringbuf,
            Err(err) => {
                error!("error while trying to get the report ring_buf");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        Ok(ring_buf)
    }

    /// take the CW_ALLOWED_PID HashMap map from the blocker
    pub fn get_pid_map(
        ebpf: &mut Ebpf,
    ) -> CardwireEbpfResult<HashMap<aya::maps::MapData, u32, u32>> {
        let map_str = "CW_ALLOWED_PID";
        let map = match ebpf.take_map(map_str) {
            Some(map) => map,
            None => {
                error!("error while trying to take map {}", map_str);
                return Err(CardwireEbpfError::MissingMap {
                    name: map_str.to_string(),
                });
            }
        };
        let map: HashMap<aya::maps::MapData, u32, u32> = match HashMap::try_from(map) {
            Ok(map) => map,
            Err(err) => {
                error!("error while trying to get the allowed_pid map");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        Ok(map)
    }

    /// take the CW_FORCED_PID HashMap map from the blocker
    pub fn get_forced_pid_map(
        ebpf: &mut Ebpf,
    ) -> CardwireEbpfResult<HashMap<aya::maps::MapData, u32, u32>> {
        let map_str = "CW_FORCED_PID";
        let map = match ebpf.take_map(map_str) {
            Some(map) => map,
            None => {
                error!("error while trying to take map {}", map_str);
                return Err(CardwireEbpfError::MissingMap {
                    name: map_str.to_string(),
                });
            }
        };
        let map: HashMap<aya::maps::MapData, u32, u32> = match HashMap::try_from(map) {
            Ok(map) => map,
            Err(err) => {
                error!("error while trying to get the forced_pid map");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        Ok(map)
    }

    /// take the CW_MODE Array map from the blocker
    pub fn get_mode_map(&mut self) -> CardwireEbpfResult<Array<aya::maps::MapData, u8>> {
        let map_str = "CW_MODE";
        let map = match self.ebpf.take_map(map_str) {
            Some(map) => map,
            None => {
                error!("error while trying to take map {}", map_str);
                return Err(CardwireEbpfError::MissingMap {
                    name: map_str.to_string(),
                });
            }
        };
        let array: Array<aya::maps::MapData, u8> = match Array::try_from(map) {
            Ok(array) => array,
            Err(err) => {
                error!("error while trying to get the mode array");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        Ok(array)
    }

    pub fn get_ebpf_logger(
        &mut self,
    ) -> Result<AsyncFd<EbpfLogger<&'static dyn Log>>, CardwireEbpfError> {
        let logger = match EbpfLogger::init(&mut self.ebpf) {
            Ok(logger) => logger,
            Err(err) => {
                error!("failed to initialize eBPF logger");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        let async_fd = match AsyncFd::with_interest(logger, Interest::READABLE) {
            Ok(fd) => fd,
            Err(err) => {
                error!("couldn't get the async_fd for ebpf_logger");
                return Err(CardwireEbpfError::aya(err));
            }
        };
        Ok(async_fd)
    }
}

fn is_lockdown_enabled() -> bool {
    let path = Path::new("/sys/kernel/security/lockdown");
    if let Ok(entry) = fs::read_to_string(path)
        && (entry.contains("[integrity]") || entry.contains("[confidentiality]"))
    {
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_comm_to_key_short_string() {
        let key = EbpfBlocker::comm_to_key("pacman");
        assert_eq!(&key[..6], b"pacman");
        assert_eq!(&key[6..], &[0u8; 10]);
    }

    #[test]
    fn test_comm_to_key_exact_15_bytes() {
        let name = "123456789012345";
        let key = EbpfBlocker::comm_to_key(name);
        assert_eq!(&key[..15], name.as_bytes());
        assert_eq!(key[15], 0);
    }

    #[test]
    fn test_comm_to_key_truncates_to_15_bytes_reserving_nul() {
        let name = "1234567890123456789";
        let key = EbpfBlocker::comm_to_key(name);
        assert_eq!(&key[..15], b"123456789012345");
        assert_eq!(key[15], 0);
    }

    #[test]
    fn same_inode_with_different_names_is_not_the_same_key() {
        let card = InodeKey::new("card1", 259);
        let render = InodeKey::new("renderD129", 259);

        assert_ne!(card, render);
        assert_eq!(card.ino, render.ino);
    }

    #[test]
    fn short_names_are_zero_padded() {
        let key = InodeKey::new("sys", 13670);

        assert_eq!(&key.name[..3], b"sys");
        assert_eq!(&key.name[3..], &[0u8; 61]);
        assert_eq!(key.ino, 13670);
    }

    #[test]
    fn names_longer_than_63_bytes_are_truncated() {
        let long = "x".repeat(100);
        let key = InodeKey::new(&long, 1);

        assert_eq!(&key.name[..63], &long.as_bytes()[..63]);
        assert_eq!(&key.name[63..], &[0u8; 1]);
    }
}

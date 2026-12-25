//! The running processes by image name, with their command lines (Win32_Process in host.ps1).
use crate::platform::Proc;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub fn list(image: &str) -> Vec<Proc> {
    let want = image.replace('\'', "").to_lowercase();
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    sys.processes()
        .iter()
        .filter(|(_, p)| p.name().to_string_lossy().to_lowercase() == want)
        .map(|(pid, p)| Proc {
            pid: pid.as_u32(),
            cmd: p
                .cmd()
                .iter()
                .map(|c| c.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" "),
        })
        .collect()
}

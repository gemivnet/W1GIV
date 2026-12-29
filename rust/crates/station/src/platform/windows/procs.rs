//! The running processes by image name, with their command lines (Win32_Process in host.ps1).
use crate::platform::Proc;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// An error when the list cannot be had: that is not the same as nothing running.
pub fn list(image: &str) -> anyhow::Result<Vec<Proc>> {
    let want = image.replace('\'', "").to_lowercase();
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    // this program is always among them
    if sys.processes().is_empty() {
        anyhow::bail!("the process list cannot be read");
    }
    Ok(sys
        .processes()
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
        .collect())
}

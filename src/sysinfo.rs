//! The operating system's name and version, for the JSON output.

/// For example "Windows 11 Pro 25H2 (build 26300)", "Ubuntu 26.04 LTS
/// (Linux 6.17.0)" or "macOS 15.1".
pub fn os_version() -> String {
    imp::os_version().unwrap_or_else(|| std::env::consts::OS.to_string())
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read(name: &str) -> Option<String> {
        let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let value = wide(name);
        let mut buf = [0u16; 256];
        let mut size = size_of_val(&buf) as u32;
        // SAFETY: the key and value names are NUL-terminated, and `buf` with
        // its byte size is a valid output buffer.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    pub fn os_version() -> Option<String> {
        let build = read("CurrentBuildNumber")?;
        let mut product = read("ProductName").unwrap_or_else(|| "Windows".into());
        // ProductName still says "Windows 10" on Windows 11.
        if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
            product = product.replace("Windows 10", "Windows 11");
        }
        let display = read("DisplayVersion")
            .map(|d| format!(" {d}"))
            .unwrap_or_default();
        Some(format!("{product}{display} (build {build})"))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn os_version() -> Option<String> {
        let out = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()?;
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!v.is_empty()).then(|| format!("macOS {v}"))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    pub fn os_version() -> Option<String> {
        let release = std::fs::read_to_string("/etc/os-release").ok();
        let name = release.as_deref().and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_string())
        });
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .map(|k| k.trim().to_string());
        match (name, kernel) {
            (Some(n), Some(k)) => Some(format!("{n} (Linux {k})")),
            (Some(n), None) => Some(n),
            (None, Some(k)) => Some(format!("Linux {k}")),
            (None, None) => None,
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn os_version() -> Option<String> {
        None
    }
}

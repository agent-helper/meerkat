//! The operating system the Host runs on and its version, for `HostIdentity` to show
//! ("macOS" / "26.1", "Ubuntu" / "24.04", "Windows" / "11 24H2"). Read once per process;
//! either part is absent where it cannot be read. Display only: nothing decides on it.

use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OsInfo {
    pub name: Option<String>,
    pub version: Option<String>,
}

/// This machine's OS, read on first use.
pub fn os_info() -> &'static OsInfo {
    static INFO: OnceLock<OsInfo> = OnceLock::new();
    INFO.get_or_init(|| {
        let info = read();
        OsInfo {
            name: info.name.and_then(clean),
            version: info.version.and_then(clean),
        }
    })
}

/// What the protocol accepts: printable, non-empty, at most 128 bytes.
fn clean(value: String) -> Option<String> {
    let value: String = value.chars().filter(|c| !c.is_control()).collect();
    let value = value.trim();
    if value.is_empty() || value.len() > 128 {
        return None;
    }
    Some(value.to_string())
}

#[cfg(target_os = "macos")]
fn read() -> OsInfo {
    use objc2_foundation::NSProcessInfo;
    let v = NSProcessInfo::processInfo().operatingSystemVersion();
    let version = if v.patchVersion > 0 {
        format!("{}.{}.{}", v.majorVersion, v.minorVersion, v.patchVersion)
    } else {
        format!("{}.{}", v.majorVersion, v.minorVersion)
    };
    OsInfo {
        name: Some("macOS".into()),
        version: Some(version),
    }
}

#[cfg(target_os = "linux")]
fn read() -> OsInfo {
    ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .map(|text| parse_os_release(&text))
        .unwrap_or(OsInfo {
            name: Some("Linux".into()),
            version: None,
        })
}

/// `NAME` and `VERSION_ID` of an os-release file ("Ubuntu", "24.04"); "Linux" without a name.
#[cfg(any(target_os = "linux", test))]
fn parse_os_release(text: &str) -> OsInfo {
    let value = |key: &str| {
        text.lines().find_map(|line| {
            let rest = line.trim().strip_prefix(key)?.strip_prefix('=')?;
            let rest = rest.trim();
            let unquoted = rest
                .strip_prefix('"')
                .and_then(|r| r.strip_suffix('"'))
                .or_else(|| rest.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
                .unwrap_or(rest);
            Some(unquoted.to_string()).filter(|v| !v.trim().is_empty())
        })
    };
    OsInfo {
        name: value("NAME").or_else(|| Some("Linux".into())),
        version: value("VERSION_ID"),
    }
}

#[cfg(windows)]
fn read() -> OsInfo {
    let build = registry_string("CurrentBuild");
    let display = registry_string("DisplayVersion");
    // ProductName still says "Windows 10" on Windows 11; the build tells them apart.
    let major = build
        .as_deref()
        .and_then(|b| b.parse::<u32>().ok())
        .map(|b| if b >= 22000 { "11" } else { "10" });
    let version = match (major, display, build) {
        (Some(major), Some(display), _) => Some(format!("{major} {display}")),
        (Some(major), None, Some(build)) => Some(format!("{major} ({build})")),
        _ => None,
    };
    OsInfo {
        name: Some("Windows".into()),
        version,
    }
}

/// A string value under `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`.
#[cfg(windows)]
fn registry_string(value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0"
        .encode_utf16()
        .collect();
    let name: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = [0u16; 128];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: key and name are NUL-terminated; the buffer is valid for `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    Some(text.trim_end_matches('\0').to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn read() -> OsInfo {
    OsInfo::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_gives_the_distribution_and_its_version() {
        let info = parse_os_release(
            "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nID=ubuntu\n",
        );
        assert_eq!(info.name.as_deref(), Some("Ubuntu"));
        assert_eq!(info.version.as_deref(), Some("24.04"));
    }

    #[test]
    fn os_release_without_a_version_still_names_the_system() {
        let info = parse_os_release("NAME='Arch Linux'\nBUILD_ID=rolling\n");
        assert_eq!(info.name.as_deref(), Some("Arch Linux"));
        assert_eq!(info.version, None);
        assert_eq!(parse_os_release("").name.as_deref(), Some("Linux"));
    }

    #[test]
    fn only_values_the_protocol_accepts_are_reported() {
        assert_eq!(clean("  26.1\n".into()).as_deref(), Some("26.1"));
        assert_eq!(clean("   ".into()), None);
        assert_eq!(clean("x".repeat(129)), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn this_machine_reports_its_system() {
        let info = os_info();
        assert!(info.name.is_some());
        #[cfg(target_os = "macos")]
        assert!(info.version.as_deref().is_some_and(|v| v.contains('.')));
    }
}

//! Native compiler host and application target policy. Cross-OS builds need a
//! separate SDK/linker setup and are rejected instead of silently using host libs.
use std::path::{Path, PathBuf};

pub const TOOLCHAIN: &str = "nightly-2026-12-03";
pub const WINDOWS_GNU: &str = "x86_64-pc-windows-gnu";
pub const WINDOWS_MSVC: &str = "x86_64-pc-windows-msvc";
pub const LINUX_GNU: &str = "x86_64-unknown-linux-gnu";

pub fn host_target() -> &'static str {
    env!("PYRUSTC_HOST")
}

pub fn host_toolchain() -> String {
    format!("{TOOLCHAIN}-{}", host_target())
}

pub fn compatible_toolchain(requested: &str) -> bool {
    requested == TOOLCHAIN || requested == host_toolchain()
}

pub fn resolve_target(requested: Option<&str>) -> Result<&str, String> {
    let target = requested.unwrap_or(host_target());
    match (host_target(), target) {
        (WINDOWS_GNU, WINDOWS_GNU | WINDOWS_MSVC) | (LINUX_GNU, LINUX_GNU) => Ok(target),
        (_, WINDOWS_GNU | WINDOWS_MSVC | LINUX_GNU) => Err(format!(
            "target {target} cannot be built by host {}; build on a supported native host with its matching SDK",
            host_target()
        )),
        _ => Err(format!("unsupported target {target}")),
    }
}

pub fn executable_extension(target: &str) -> Option<&'static str> {
    match target {
        WINDOWS_GNU | WINDOWS_MSVC => Some("exe"),
        _ => None,
    }
}

pub fn rustup_proxy(name: &str) -> PathBuf {
    let filename = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from)
                .map(|home| home.join(".cargo"))
        });
    cargo_home
        .map(|home| home.join("bin").join(&filename))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(filename))
}

pub fn linker(sysroot: &Path, target: &str) -> Option<PathBuf> {
    matches!(target, WINDOWS_GNU | WINDOWS_MSVC).then(|| {
        sysroot
            .join("lib/rustlib")
            .join(host_target())
            .join("bin/rust-lld.exe")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_toolchain_contract_follow_the_actual_host() {
        assert_eq!(resolve_target(None).unwrap(), host_target());
        assert!(compatible_toolchain(TOOLCHAIN));
        assert!(compatible_toolchain(&host_toolchain()));
        assert!(!compatible_toolchain("nightly-2026-12-02"));
        let foreign = if host_target() == LINUX_GNU {
            WINDOWS_GNU
        } else {
            LINUX_GNU
        };
        assert!(!compatible_toolchain(&format!("{TOOLCHAIN}-{foreign}")));
        assert!(resolve_target(Some(foreign)).is_err());
        assert!(resolve_target(Some("aarch64-unknown-linux-gnu")).is_err());
    }

    #[test]
    fn filename_extensions_are_target_specific() {
        assert_eq!(executable_extension(WINDOWS_GNU), Some("exe"));
        assert_eq!(executable_extension(WINDOWS_MSVC), Some("exe"));
        assert_eq!(executable_extension(LINUX_GNU), None);
    }
}

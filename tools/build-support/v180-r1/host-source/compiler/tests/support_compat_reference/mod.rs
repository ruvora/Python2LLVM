use std::process::Command;

/// A 3.14 golden is never replayed against an incidental system Python 3.11
/// (or PyPy). The checked-in source hash and golden remain mandatory even when
/// the exact reference family is absent from a Linux build container.
pub fn available(command: &mut Command) -> bool {
    command
        .args([
            "-c",
            "import sys; print(sys.implementation.name, sys.version_info[:2])",
        ])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).trim() == "cpython (3, 14)"
        })
}

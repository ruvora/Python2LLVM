//! Optional native modules are loaded only after resolving a real import.
//! Programs without these imports retain the original runtime dependency set.
use crate::sdk::Registry;
use std::path::PathBuf;

pub fn register(registry: &mut Registry, module: &str) -> Result<(), String> {
    if registry.modules.contains_key(module) {
        return Ok(());
    }
    let package = match module {
        "pyrustc.http" => "web-runtime",
        "pyrust_sqlite" => "web-db",
        _ => return Ok(()),
    };
    let root = std::env::var_os("PYRUSTC_BUILTIN_SDK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("crate directory")
                .to_path_buf()
        });
    let incoming = Registry::from_manifest(&root.join(package).join("pyrustc-sdk.json"))?;
    for (name, item) in incoming.crates {
        if registry.crates.insert(name.clone(), item).is_some() {
            return Err(format!("duplicate builtin SDK crate {name}"));
        }
    }
    for (name, item) in incoming.types {
        if registry.types.insert(name.clone(), item).is_some() {
            return Err(format!("duplicate builtin SDK type {name}"));
        }
    }
    for (name, item) in incoming.functions {
        if registry.functions.insert(name.clone(), item).is_some() {
            return Err(format!("duplicate builtin SDK function {name}"));
        }
    }
    registry.modules.extend(incoming.modules);
    Ok(())
}

//! Linux deployment metadata consumed by the original `sysconfig` module.
use crate::{modules::RegisteredModule, *};
use std::path::Path;

const TARGET: &str = env!("PYRUSTC_COMPAT_TARGET");
pub(crate) const DATA_MODULE: &str =
    concat!("_sysconfigdata__linux_", env!("PYRUSTC_COMPAT_TARGET"));
const TZPATH: &str = "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: DATA_MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn deployment_prefix(executable: &Path) -> RuntimeResult<&str> {
    let directory = executable.parent().ok_or_else(|| {
        RuntimeError::RuntimeError("cannot determine the native executable directory".into())
    })?;
    directory.to_str().ok_or(RuntimeError::Unsupported(
        "non-UTF-8 native executable directory requires surrogate-escape support",
    ))
}

pub(crate) fn install_sys_path_metadata(
    heap: &Heap,
    module: ObjectHandle,
    executable: &str,
) -> RuntimeResult<()> {
    let prefix = Value::from(deployment_prefix(Path::new(executable))?);
    // A standalone executable uses its containing directory as the deployment
    // prefix. The initial base and active prefix are the same installation.
    for name in ["prefix", "exec_prefix", "base_prefix", "base_exec_prefix"] {
        heap.set_attr(module, name, prefix.clone())?;
    }
    heap.set_attr(module, "platlibdir", Value::from("lib"))?;
    heap.set_attr(module, "abiflags", Value::from(""))
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.expect("native sysconfig data module initializer");
    let executable = std::env::current_exe().map_err(|error| {
        RuntimeError::RuntimeError(format!("cannot determine native executable: {error}"))
    })?;
    let prefix = deployment_prefix(&executable)?;
    let variables = heap.dict()?;
    let _variables = heap.root(Value::Object(variables))?;
    for (name, value) in [
        ("TZPATH", TZPATH),
        ("prefix", prefix),
        ("exec_prefix", prefix),
        ("MULTIARCH", TARGET),
        ("ABIFLAGS", ""),
    ] {
        heap.dict_set(variables, Value::from(name), Value::from(value))?;
    }
    heap.set_attr(module, "build_time_vars", Value::Object(variables))?;
    Ok(Value::None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysconfig_data_matches_the_native_target_and_initial_deployment_prefix() {
        let mut heap = Heap::new();
        let sys = heap.import_module("sys").unwrap();
        let sys_value = sys.get().unwrap();
        let executable = heap
            .get_attribute(sys_value.clone(), "executable")
            .unwrap()
            .get()
            .unwrap();
        let Value::Unicode(executable) = executable else {
            panic!("native executable path")
        };
        let prefix = Value::from(deployment_prefix(Path::new(executable.as_ref())).unwrap());
        for name in ["prefix", "exec_prefix", "base_prefix", "base_exec_prefix"] {
            assert_eq!(
                heap.get_attribute(sys_value.clone(), name)
                    .unwrap()
                    .get()
                    .unwrap(),
                prefix
            );
        }
        let implementation = heap.get_attribute(sys_value, "implementation").unwrap();
        assert_eq!(
            heap.get_attribute(implementation.get().unwrap(), "_multiarch")
                .unwrap()
                .get()
                .unwrap(),
            Value::from(TARGET)
        );

        let module = heap.import_module(DATA_MODULE).unwrap();
        let values = heap
            .get_attribute(module.get().unwrap(), "build_time_vars")
            .unwrap();
        let dictionary = values.get().unwrap().object().unwrap();
        assert_eq!(
            heap.dict_get(dictionary, &Value::from("TZPATH")).unwrap(),
            Some(Value::from(TZPATH))
        );
        assert_eq!(
            heap.dict_get(dictionary, &Value::from("prefix")).unwrap(),
            Some(prefix)
        );
        assert_eq!(
            heap.dict_get(dictionary, &Value::from("EXT_SUFFIX"))
                .unwrap(),
            None
        );
    }
}

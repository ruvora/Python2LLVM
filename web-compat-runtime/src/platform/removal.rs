//! OS pathname removal with genuine directory-relative lookup on Linux.
use super::*;
use num_traits::ToPrimitive;
use std::ffi::c_int;

fn directory_fd(heap: &Heap, value: &Value) -> RuntimeResult<Option<c_int>> {
    if *value == Value::None {
        return Ok(None);
    }
    let number = if let Some(number) = heap.native_integer(value)? {
        number
    } else if let Some(result) = crate::invoke_special(heap, value, "__index__", &[])? {
        let result = result.get()?;
        heap.native_integer(&result)?
            .ok_or(RuntimeError::TypeError(format!(
                "__index__ returned non-int (type {})",
                typename(heap, &result)?
            )))?
    } else {
        return Err(RuntimeError::TypeError(format!(
            "argument should be integer or None, not {}",
            typename(heap, value)?
        )));
    };
    number.to_i32().map(Some).ok_or(RuntimeError::OverflowError(
        if number.sign() == num_bigint::Sign::Minus {
            "fd is less than minimum".into()
        } else {
            "fd is greater than maximum".into()
        },
    ))
}

fn remove_path(heap: &Heap, call: BoundCall, name: &str, directory: bool) -> RuntimeResult<Value> {
    let path = call.get("path").expect("bound removal path").clone();
    let filename = filesystem_path(heap, path, Some(name))?;
    let filename_value = filename.get()?;
    let path = path_from_value(heap, &filename_value, name)?;
    let fd = directory_fd(
        heap,
        call.get("dir_fd").expect("bound directory descriptor"),
    )?;

    #[cfg(target_os = "linux")]
    let result = {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        let path = CString::new(path.as_os_str().as_bytes()).expect("validated path has no NUL");
        let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
        // The owned C string is valid throughout this syscall. The borrowed
        // descriptor stays open and relative lookup occurs in the kernel.
        let status = unsafe { libc::unlinkat(fd.unwrap_or(libc::AT_FDCWD), path.as_ptr(), flags) };
        os_result(status == 0)
    };
    #[cfg(windows)]
    let result = {
        // CPython's default descriptor sentinel on Windows is -100.
        if fd.is_some_and(|number| number != -100) {
            let exception = heap.builtin_exception(
                BuiltinType::NotImplementedError,
                vec![Value::from("dir_fd unavailable on this platform")],
                None,
            )?;
            return Err(heap.raise(exception)?);
        }
        remove_windows(&path, directory)
    };
    match result {
        Ok(()) => Ok(Value::None),
        Err(error) => failure(heap, error, Some(filename_value)),
    }
}

fn os_result(success: bool) -> std::io::Result<()> {
    if success {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn remove_windows(path: &Path, directory: bool) -> std::io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::FileTypeExt};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeleteFileW(path: *const u16) -> i32;
        fn RemoveDirectoryW(path: *const u16) -> i32;
    }

    // Windows removes a directory symlink through RemoveDirectoryW. Use
    // DeleteFileW for ordinary files so read-only attributes are respected.
    let directory_link = !directory
        && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink_dir());
    let path = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let status = if directory || directory_link {
        // The owned NUL-terminated buffer outlives the Win32 call.
        unsafe { RemoveDirectoryW(path.as_ptr()) }
    } else {
        unsafe { DeleteFileW(path.as_ptr()) }
    };
    os_result(status != 0)
}

fn unlink(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    remove_path(heap, call, "unlink", false)
}

fn remove(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    remove_path(heap, call, "remove", false)
}

fn rmdir(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    remove_path(heap, call, "rmdir", true)
}

pub(super) fn install(
    heap: &Heap,
    module: ObjectHandle,
    exports: &mut Vec<Value>,
) -> RuntimeResult<()> {
    for (name, code, doc) in [
        (
            "unlink",
            unlink as NativeCode,
            "Remove a file (same as remove()).",
        ),
        ("remove", remove, "Remove a file (same as unlink())."),
        ("rmdir", rmdir, "Remove a directory."),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: native_os_backend().into(),
                signature: Signature {
                    parameters: vec![
                        Parameter::required("path", ParameterKind::PositionalOrKeyword),
                        Parameter::defaulted("dir_fd", ParameterKind::KeywordOnly, Value::None),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        let _function = heap.root(Value::Object(function))?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.store_native_method_text_signature(
            function,
            Some("($module, /, path, *, dir_fd=None)".into()),
        )?;
        heap.store_native_method_doc(function, Some(doc.into()))?;
        heap.set_attr(module, name, Value::Object(function))?;
        exports.push(Value::from(name));
    }
    Ok(())
}

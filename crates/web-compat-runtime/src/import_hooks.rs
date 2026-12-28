//! Python import statements dispatch through their captured builtin mapping.
//! The default hook calls the actual registered native module engine.
use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, Heap, ObjectKind, RootGuard, RuntimeError,
    RuntimeResult, Value,
};
use num_traits::ToPrimitive;

impl Heap {
    pub fn import_statement(
        &mut self,
        name: &str,
        globals: Value,
        locals: Value,
        fromlist: Value,
        level: i64,
    ) -> RuntimeResult<RootGuard> {
        let builtins = match self.current_frame_builtins()? {
            Some(value) => value,
            None => Value::Object(self.builtins()?),
        };
        self.import_statement_with_builtins(builtins, name, globals, locals, fromlist, level)
    }
    /// Explicit snapshot is used for the enclosing module frame. Values, their
    /// identities and the original fromlist/level are passed to the hook intact.
    pub fn import_statement_with_builtins(
        &mut self,
        builtins: Value,
        name: &str,
        globals: Value,
        locals: Value,
        fromlist: Value,
        level: i64,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(builtins.clone())?,
            self.root(globals.clone())?,
            self.root(locals.clone())?,
            self.root(fromlist.clone())?,
        ];
        let Some(mapping) = builtins.object() else {
            return Err(RuntimeError::TypeError(
                "builtin mapping is not subscriptable".into(),
            ));
        };
        let hook = match self.kind(mapping)? {
            ObjectKind::Dict => self.dict_get(mapping, &Value::from("__import__"))?,
            ObjectKind::Module => self.get_attr(mapping, "__import__")?,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "custom builtin mapping import lookup is not implemented",
                ));
            }
        }
        .ok_or_else(|| RuntimeError::ImportError("__import__ not found".into()))?;
        let callable = hook
            .object()
            .ok_or_else(|| RuntimeError::TypeError("__import__ is not callable".into()))?;
        self.call(
            callable,
            CallArgs {
                arguments: vec![
                    Value::from(name),
                    globals,
                    locals,
                    fromlist,
                    Value::from(level),
                ]
                .into_iter()
                .map(Argument::Positional)
                .collect(),
            },
        )
    }
}

fn level_integer(heap: &Heap, value: &Value) -> RuntimeResult<i32> {
    let value = match value {
        Value::Int(value) => value.clone(),
        Value::Bool(value) => i64::from(*value).into(),
        _ => {
            let result = crate::invoke_special(heap, value, "__index__", &[])?
                .ok_or_else(|| RuntimeError::TypeError("level must be an integer".into()))?;
            match result.get()? {
                Value::Int(value) => value,
                Value::Bool(value) => i64::from(value).into(),
                _ => return Err(RuntimeError::TypeError("__index__ returned non-int".into())),
            }
        }
    };
    value.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })
}

fn missing_attribute(heap: &Heap, error: RuntimeError) -> RuntimeResult<bool> {
    let missing = heap.error_matches(&error, BuiltinType::AttributeError)?;
    if missing {
        if let RuntimeError::Raised(exception) = error {
            heap.clear_exception(exception)?;
        }
        Ok(true)
    } else {
        Err(error)
    }
}

fn optional_attribute(
    heap: &mut Heap,
    value: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    if value.object().is_none() {
        return Ok(None);
    }
    match heap.get_attribute(value.clone(), name) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            missing_attribute(heap, error)?;
            Ok(None)
        }
    }
}

fn package_name(heap: &mut Heap, globals: &Value) -> RuntimeResult<String> {
    let Some(dictionary) = globals.object() else {
        return Err(RuntimeError::TypeError("globals must be a dict".into()));
    };
    if heap.kind(dictionary)? != ObjectKind::Dict {
        return Err(RuntimeError::TypeError("globals must be a dict".into()));
    }
    let package = heap.dict_get(dictionary, &Value::from("__package__"))?;
    let spec = heap.dict_get(dictionary, &Value::from("__spec__"))?;
    let package = if let Some(package) = package.filter(|package| !matches!(package, Value::None)) {
        if !matches!(package, Value::Unicode(_)) {
            return Err(RuntimeError::TypeError("package must be a string".into()));
        }
        if let Some(spec) = spec.filter(|spec| !matches!(spec, Value::None)) {
            let parent = heap.get_attribute(spec, "parent")?.get()?;
            // Computing this comparison can itself invoke Python slots. Warning
            // emission for unequal __package__/spec.parent remains a later gate.
            let equal =
                crate::compare_values(heap, package.clone(), parent, crate::Comparison::Equal)?;
            crate::truthy(heap, &equal)?;
        }
        package
    } else if let Some(spec) = spec.filter(|spec| !matches!(spec, Value::None)) {
        heap.get_attribute(spec, "parent")?.get()?
    } else {
        let name = heap
            .dict_get(dictionary, &Value::from("__name__"))?
            .ok_or_else(|| RuntimeError::KeyError("'__name__' not in globals".into()))?;
        let Value::Unicode(name) = name else {
            return Err(RuntimeError::TypeError("__name__ must be a string".into()));
        };
        if heap
            .dict_get(dictionary, &Value::from("__path__"))?
            .is_some()
        {
            Value::Unicode(name)
        } else {
            Value::from(
                name.rsplit_once('.')
                    .map(|(parent, _)| parent)
                    .unwrap_or(""),
            )
        }
    };
    let Value::Unicode(package) = package else {
        return Err(RuntimeError::TypeError("package must be a string".into()));
    };
    if package.is_empty() {
        return Err(RuntimeError::ImportError(
            "attempted relative import with no known parent package".into(),
        ));
    }
    Ok(package.to_string())
}

pub(crate) fn resolved_name(name: &str, package: &str, level: i32) -> RuntimeResult<String> {
    let mut base = package;
    for _ in 1..level {
        base = base
            .rsplit_once('.')
            .map(|(parent, _)| parent)
            .ok_or_else(|| {
                RuntimeError::ImportError(
                    "attempted relative import beyond top-level package".into(),
                )
            })?;
    }
    Ok(if name.is_empty() {
        base.into()
    } else {
        format!("{base}.{name}")
    })
}

// The native registry is the complete provider set for this finite AOT graph.
// An absent child can be ignored before loading; an existing provider's error
// must propagate. This never catches a dependency failure by its display text.
fn handle_fromlist(heap: &mut Heap, module: Value, fromlist: Value) -> RuntimeResult<()> {
    let _roots = [heap.root(module.clone())?, heap.root(fromlist.clone())?];
    let initial = crate::get_iterator(heap, fromlist)?;
    let mut iterators = vec![(initial, false)];
    while let Some((iterator, recursive)) = iterators.last() {
        let recursive = *recursive;
        let Some(item) = crate::iterator_next(heap, &iterator.get()?)? else {
            iterators.pop();
            continue;
        };
        let Value::Unicode(name) = item.get()? else {
            return Err(RuntimeError::TypeError(
                "Item in from list must be str".into(),
            ));
        };
        if name.as_ref() == "*" {
            if !recursive {
                if optional_attribute(heap, &module, "__all__")?.is_some() {
                    let all = heap.get_attribute(module.clone(), "__all__")?;
                    let iterator = crate::get_iterator(heap, all.get()?)?;
                    iterators.push((iterator, true));
                }
            }
            continue;
        }
        if optional_attribute(heap, &module, &name)?.is_some() {
            continue;
        }
        let module_name = heap.get_attribute(module.clone(), "__name__")?.get()?;
        let Value::Unicode(module_name) = module_name else {
            return Err(RuntimeError::TypeError(
                "module __name__ must be str".into(),
            ));
        };
        let child = format!("{module_name}.{name}");
        let cache = heap.modules_dict()?;
        if heap
            .dict_get(cache, &Value::from(child.as_str()))?
            .is_some()
            || heap.module_child_provider(&child)?
        {
            heap.import_module(&child)?;
        }
    }
    Ok(())
}

pub(crate) fn builtin_import(
    heap: &mut Heap,
    omitted_globals: Option<crate::ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let level = level_integer(
        heap,
        arguments
            .get("level")
            .expect("builtin signature binds level"),
    )?;
    let Value::Unicode(name) = arguments.get("name").expect("builtin signature binds name") else {
        return Err(RuntimeError::TypeError(
            "module name must be a string".into(),
        ));
    };
    if level < 0 {
        return Err(RuntimeError::ValueError("level must be >= 0".into()));
    }
    if level == 0 && name.is_empty() {
        return Err(RuntimeError::ValueError("Empty module name".into()));
    }
    let fromlist = arguments
        .get("fromlist")
        .expect("builtin signature binds fromlist");
    let globals = arguments
        .get("globals")
        .expect("builtin signature binds globals");
    if level > 0 && globals.object() == omitted_globals {
        return Err(RuntimeError::KeyError("'__name__' not in globals".into()));
    }
    let full_name = if level == 0 {
        name.to_string()
    } else {
        resolved_name(name, &package_name(heap, globals)?, level)?
    };
    let module = heap.import_module(&full_name)?;
    if !crate::truthy(heap, fromlist)? {
        if !name.contains('.') {
            return module.get();
        }
        if level == 0 {
            return heap.import_module(name.split('.').next().unwrap())?.get();
        }
        if name.is_empty() {
            return module.get();
        }
        let prefix = full_name.strip_suffix(name.as_ref()).unwrap_or("");
        let selected = format!("{prefix}{}", name.split('.').next().unwrap());
        return heap
            .dict_get(heap.modules_dict()?, &Value::from(selected.clone()))?
            .ok_or_else(|| RuntimeError::KeyError(selected));
    }
    if optional_attribute(heap, &module.get()?, "__path__")?.is_some() {
        handle_fromlist(heap, module.get()?, fromlist.clone())?;
    }
    module.get()
}

use crate::{ErrorKind, PyError, PyResult};
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct ArgumentPack<T> {
    positional: Vec<T>,
    keywords: Vec<(String, T)>,
}

impl<T> ArgumentPack<T> {
    pub fn new() -> Self {
        Self {
            positional: Vec::new(),
            keywords: Vec::new(),
        }
    }
    pub fn push_positional(&mut self, value: T) {
        self.positional.push(value);
    }
    pub fn push_keyword(&mut self, name: String, value: T) -> PyResult<()> {
        if self.keywords.iter().any(|(known, _)| known == &name) {
            return Err(PyError::new(
                ErrorKind::TypeError,
                format!("multiple values for keyword argument '{name}'"),
            ));
        }
        self.keywords.push((name, value));
        Ok(())
    }
}

impl<T> Default for ArgumentPack<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct BoundArguments<T> {
    parameters: BTreeMap<String, T>,
    varargs: Vec<T>,
    kwargs: Vec<(String, T)>,
}

impl<T: Clone> ArgumentPack<T> {
    pub fn positional_values(&self) -> Vec<T> {
        self.positional.clone()
    }
    pub fn keyword_values(&self) -> Vec<(String, T)> {
        self.keywords.clone()
    }
    pub fn first_positional(&self) -> PyResult<T> {
        self.positional.first().cloned().ok_or_else(|| {
            PyError::new(
                ErrorKind::TypeError,
                "an exception initializer requires an instance argument",
            )
        })
    }
    pub fn without_first_positional(&self) -> Self {
        Self {
            positional: self.positional.iter().skip(1).cloned().collect(),
            keywords: self.keywords.clone(),
        }
    }
    pub fn reject_keywords(&self) -> PyResult<()> {
        if self.keywords.is_empty() {
            Ok(())
        } else {
            Err(PyError::new(
                ErrorKind::TypeError,
                "exception constructors do not accept keyword arguments",
            ))
        }
    }
    pub fn bind(
        &self,
        positional: &[&str],
        positional_only: &[&str],
        keyword_only: &[&str],
        required: &[&str],
        vararg: bool,
        kwarg: bool,
    ) -> PyResult<BoundArguments<T>> {
        if !vararg && self.positional.len() > positional.len() {
            return Err(PyError::new(
                ErrorKind::TypeError,
                format!(
                    "expected at most {} positional arguments, got {}",
                    positional.len(),
                    self.positional.len()
                ),
            ));
        }
        let mut parameters = BTreeMap::new();
        for (name, value) in positional.iter().zip(&self.positional) {
            parameters.insert((*name).to_owned(), value.clone());
        }
        let varargs = self
            .positional
            .iter()
            .skip(positional.len())
            .cloned()
            .collect();
        let mut kwargs = Vec::new();
        for (name, value) in &self.keywords {
            if positional_only.contains(&name.as_str()) {
                if kwarg {
                    kwargs.push((name.clone(), value.clone()));
                    continue;
                }
                return Err(PyError::new(
                    ErrorKind::TypeError,
                    format!("'{name}' is a positional-only parameter"),
                ));
            }
            if positional.contains(&name.as_str()) || keyword_only.contains(&name.as_str()) {
                if parameters.insert(name.clone(), value.clone()).is_some() {
                    return Err(PyError::new(
                        ErrorKind::TypeError,
                        format!("multiple values for parameter '{name}'"),
                    ));
                }
            } else if kwarg {
                kwargs.push((name.clone(), value.clone()));
            } else {
                return Err(PyError::new(
                    ErrorKind::TypeError,
                    format!("unexpected keyword argument '{name}'"),
                ));
            }
        }
        for name in required {
            if !parameters.contains_key(*name) {
                return Err(PyError::new(
                    ErrorKind::TypeError,
                    format!("missing argument '{name}'"),
                ));
            }
        }
        Ok(BoundArguments {
            parameters,
            varargs,
            kwargs,
        })
    }
}

impl<T: Clone> BoundArguments<T> {
    pub fn argument(&self, name: &str) -> Option<T> {
        self.parameters.get(name).cloned()
    }
    pub fn varargs(&self) -> Vec<T> {
        self.varargs.clone()
    }
    pub fn kwargs(&self) -> Vec<(String, T)> {
        self.kwargs.clone()
    }
}

pub fn argument_type_error<T>(name: &str, expected: &str) -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::TypeError,
        format!("argument '{name}' does not match expected type {expected}"),
    ))
}
pub fn keyword_key_error<T>() -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::TypeError,
        "keywords must be strings",
    ))
}
pub fn missing_argument<T>(name: &str) -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::TypeError,
        format!("missing argument '{name}'"),
    ))
}

impl<T: crate::PyTransfer> crate::PyTransfer for ArgumentPack<T> {
    fn ensure_transferable(&self) -> PyResult<()> {
        for value in &self.positional {
            value.ensure_transferable()?;
        }
        for (_, value) in &self.keywords {
            value.ensure_transferable()?;
        }
        Ok(())
    }
}
impl<T: crate::PyGraph> crate::PyGraph for ArgumentPack<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        for value in &self.positional {
            if value.reaches(target)? {
                return Ok(true);
            }
        }
        for (_, value) in &self.keywords {
            if value.reaches(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn graph_check(&self) -> PyResult<()> {
        for value in &self.positional {
            value.graph_check()?;
        }
        for (_, value) in &self.keywords {
            value.graph_check()?;
        }
        Ok(())
    }
}

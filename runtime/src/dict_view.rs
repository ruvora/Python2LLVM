use crate::{
    Dict, ErrorKind, GraphId, PyCompare, PyDisplay, PyEq, PyError, PyGraph, PyIdentity, PyIterable,
    PyKey, PyResult, PyTruth, container_equal,
};
use std::{cmp::Ordering, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Keys,
    Values,
    Items,
}

trait Source<T>: crate::graph::ErasedGraph {
    fn len(&self) -> PyResult<i64>;
    fn iter(&self) -> PyResult<Box<dyn Iterator<Item = PyResult<T>>>>;
}

/// A live view: it retains the dictionary, rather than a snapshot of its data.
pub struct DictView<T> {
    kind: Kind,
    source: Rc<dyn Source<T>>,
}
impl<T> Clone for DictView<T> {
    fn clone(&self) -> Self {
        Self {
            kind: self.kind,
            source: self.source.clone(),
        }
    }
}
impl<T> DictView<T> {
    pub fn len(&self) -> PyResult<i64> {
        self.source.len()
    }
    pub fn iter(&self) -> PyResult<Box<dyn Iterator<Item = PyResult<T>>>> {
        self.source.iter()
    }
}
impl<T: PyEq> DictView<T> {
    pub fn contains(&self, needle: &T) -> PyResult<bool> {
        for value in self.iter()? {
            if container_equal(&value?, needle)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn subset(&self, other: &Self) -> PyResult<bool> {
        for value in self.iter()? {
            if !other.contains(&value?)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
impl<T> PyGraph for DictView<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.source.erased_reaches(target)
    }
    fn graph_check(&self) -> PyResult<()> {
        self.source.erased_graph_check()
    }
}
impl<T> PyIterable for DictView<T> {
    type Item = T;
    type Iter = Box<dyn Iterator<Item = PyResult<T>>>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        self.iter()
    }
}
impl<T: PyDisplay> PyDisplay for DictView<T> {
    fn py_repr(&self) -> PyResult<String> {
        let values = self
            .iter()?
            .map(|value| value?.py_repr())
            .collect::<PyResult<Vec<_>>>()?;
        Ok(format!(
            "dict_{}([{}])",
            match self.kind {
                Kind::Keys => "keys",
                Kind::Values => "values",
                Kind::Items => "items",
            },
            values.join(", ")
        ))
    }
}
impl<T> PyTruth for DictView<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(self.len()? != 0)
    }
}
impl<T> PyIdentity for DictView<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(Rc::ptr_eq(&self.source, &other.source))
    }
    fn object_identity(&self) -> Option<usize> {
        Some(Rc::as_ptr(&self.source) as *const () as usize)
    }
}
impl<T: PyEq> PyEq for DictView<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        if self.py_is(other)? {
            return Ok(true);
        }
        if self.kind == Kind::Values || other.kind == Kind::Values || self.kind != other.kind {
            return Ok(false);
        }
        Ok(self.len()? == other.len()? && self.subset(other)?)
    }
    fn equality_identity(&self) -> Option<usize> {
        self.object_identity()
    }
}
impl<T: PyEq> PyCompare for DictView<T> {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
        if self.kind == Kind::Values || self.kind != other.kind {
            return Err(PyError::new(
                ErrorKind::TypeError,
                "dictionary values views do not support ordering",
            ));
        }
        let forward = self.subset(other)?;
        let backward = other.subset(self)?;
        Ok(match (forward, backward) {
            (true, true) => Some(Ordering::Equal),
            (true, false) => Some(Ordering::Less),
            (false, true) => Some(Ordering::Greater),
            _ => None,
        })
    }
}

struct Keys<K: PyKey, V> {
    dict: Dict<K, V>,
}
struct Values<K: PyKey, V> {
    dict: Dict<K, V>,
}
struct Items<K: PyKey, V> {
    dict: Dict<K, V>,
}
macro_rules! graph_source {
    ($name:ident) => {
        impl<K: PyKey + PyGraph, V: Clone + PyGraph> PyGraph for $name<K, V> {
            fn reaches(&self, target: GraphId) -> PyResult<bool> {
                self.dict.reaches(target)
            }
            fn graph_check(&self) -> PyResult<()> {
                self.dict.graph_check()
            }
        }
    };
}
graph_source!(Keys);
graph_source!(Values);
graph_source!(Items);
impl<K: PyKey + PyGraph + 'static, V: Clone + PyGraph + 'static> Source<K> for Keys<K, V> {
    fn len(&self) -> PyResult<i64> {
        self.dict.len()
    }
    fn iter(&self) -> PyResult<Box<dyn Iterator<Item = PyResult<K>>>> {
        Ok(Box::new(self.dict.iter()?))
    }
}
impl<K: PyKey + PyGraph + 'static, V: Clone + PyGraph + 'static> Source<V> for Values<K, V> {
    fn len(&self) -> PyResult<i64> {
        self.dict.len()
    }
    fn iter(&self) -> PyResult<Box<dyn Iterator<Item = PyResult<V>>>> {
        let dictionary = self.dict.clone();
        Ok(Box::new(
            self.dict.iter()?.map(move |key| dictionary.get(&key?)),
        ))
    }
}
impl<K: PyKey + PyGraph + 'static, V: Clone + PyGraph + 'static> Source<(K, V)> for Items<K, V> {
    fn len(&self) -> PyResult<i64> {
        self.dict.len()
    }
    fn iter(&self) -> PyResult<Box<dyn Iterator<Item = PyResult<(K, V)>>>> {
        let dictionary = self.dict.clone();
        Ok(Box::new(self.dict.iter()?.map(move |key| {
            let key = key?;
            let value = dictionary.get(&key)?;
            Ok((key, value))
        })))
    }
}
impl<K: PyKey + PyGraph + 'static, V: Clone + PyGraph + 'static> Dict<K, V> {
    pub fn keys_view(&self) -> PyResult<DictView<K>> {
        Ok(DictView {
            kind: Kind::Keys,
            source: Rc::new(Keys { dict: self.clone() }),
        })
    }
    pub fn values_view(&self) -> PyResult<DictView<V>> {
        Ok(DictView {
            kind: Kind::Values,
            source: Rc::new(Values { dict: self.clone() }),
        })
    }
    pub fn items_view(&self) -> PyResult<DictView<(K, V)>> {
        Ok(DictView {
            kind: Kind::Items,
            source: Rc::new(Items { dict: self.clone() }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn views_are_live_and_iteration_detects_structural_mutation() {
        let dict = Dict::new();
        dict.set("a".to_owned(), 1_i64).unwrap();
        let values = dict.values_view().unwrap();
        dict.set("b".to_owned(), 2).unwrap();
        assert_eq!(values.len().unwrap(), 2);
        let mut iter = values.iter().unwrap();
        dict.set("a".to_owned(), 3).unwrap();
        assert_eq!(iter.next().unwrap().unwrap(), 3);
        dict.set("c".to_owned(), 4).unwrap();
        assert!(iter.next().unwrap().is_err());
        assert_eq!(values.py_repr().unwrap(), "dict_values([3, 2, 4])");
        assert!(!values.py_eq(&dict.values_view().unwrap()).unwrap());
        assert!(
            dict.keys_view()
                .unwrap()
                .py_eq(&dict.keys_view().unwrap())
                .unwrap()
        );
    }
}

use crate::{CaptureGraph, Global, PyGraph, PyResult};
use std::sync::atomic::{AtomicI64, Ordering};

/// Owns the exact iterable snapshot for the iterator's lifetime. CaptureGraph
/// stores a weak probe, so finishing the loop removes this ownership edge.
pub struct TracedIterator<I, T: Clone> {
    iterator: I,
    _source: Global<T>,
    graph: CaptureGraph,
    key: i64,
}
impl CaptureGraph {
    pub fn trace_iterator<I, T: Clone + PyGraph + 'static>(
        &self,
        iterator: I,
        source: T,
    ) -> PyResult<TracedIterator<I, T>> {
        static NEXT: AtomicI64 = AtomicI64::new(-1);
        let key = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_sub(1)
            })
            .map_err(|_| crate::PyError::overflow())?;
        let source = Global::graph_from_value(source)?;
        self.register_named(key, &source);
        Ok(TracedIterator {
            iterator,
            _source: source,
            graph: self.clone(),
            key,
        })
    }
}
impl<I: Iterator, T: Clone> Iterator for TracedIterator<I, T> {
    type Item = I::Item;
    fn next(&mut self) -> Option<Self::Item> {
        self.iterator.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iterator.size_hint()
    }
}
impl<I, T: Clone> Drop for TracedIterator<I, T> {
    fn drop(&mut self) {
        self.graph.unregister_named(self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GraphId;
    use std::sync::Arc;
    #[derive(Clone)]
    struct Source(Arc<()>);
    impl PyGraph for Source {
        fn reaches(&self, target: GraphId) -> PyResult<bool> {
            Ok(target == GraphId(Arc::as_ptr(&self.0) as usize))
        }
    }
    #[test]
    fn iterators_trace_the_original_source_until_drop_without_stale_edges() {
        let graph = CaptureGraph::new();
        let original = Source(Arc::new(()));
        let target = GraphId(Arc::as_ptr(&original.0) as usize);
        let weak = Arc::downgrade(&original.0);
        let variable = Global::graph_from_value(original.clone()).unwrap();
        graph.register(&variable);
        let mut iterator = graph
            .trace_iterator(vec![1, 2].into_iter(), original)
            .unwrap();
        variable.set(Source(Arc::new(()))).unwrap();
        assert!(graph.reaches(target).unwrap());
        assert_eq!(iterator.next(), Some(1));
        assert_eq!(iterator.next(), Some(2));
        assert_eq!(iterator.next(), None);
        drop(iterator);
        assert!(!graph.reaches(target).unwrap());
        assert!(weak.upgrade().is_none());
    }
    #[test]
    fn suspension_validation_rejects_only_live_back_references() {
        #[derive(Clone)]
        struct Back(CaptureGraph);
        impl PyGraph for Back {
            fn reaches(&self, target: GraphId) -> PyResult<bool> {
                self.0.reaches(target)
            }
        }
        let graph = CaptureGraph::new();
        let cell = Global::graph_from_value(Back(graph.clone())).unwrap();
        graph.register_named(1, &cell);
        assert_eq!(
            graph.validate_suspend().unwrap_err().kind,
            crate::ErrorKind::ValueError
        );
        drop(cell);
        graph.validate_suspend().unwrap();
    }
}

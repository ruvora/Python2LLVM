use crate::PyResult;

#[derive(Clone)]
pub enum Flow<T> {
    Next,
    Return(T),
    Break,
    Continue,
}
impl<T: crate::PyGraph> crate::PyGraph for Flow<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        match self {
            Self::Return(value) => value.reaches(target),
            _ => Ok(false),
        }
    }
    fn graph_check(&self) -> PyResult<()> {
        match self {
            Self::Return(value) => value.graph_check(),
            _ => Ok(()),
        }
    }
}

pub fn outcome_is_next<T>(outcome: &PyResult<Flow<T>>) -> bool {
    matches!(outcome, Ok(Flow::Next))
}

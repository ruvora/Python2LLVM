use crate::{Request, Response, TransportResult};
use bumpalo::Bump;

/// Scratch storage owned by a single native request. The API admits only byte
/// and text buffers. Resources with destructors belong in typed Rust locals.
/// Borrowed data cannot be returned as an owned transport response.
#[derive(Default)]
pub struct RequestRegion {
    scratch: Bump,
}

impl RequestRegion {
    pub fn copy_bytes(&self, source: &[u8]) -> &[u8] {
        self.scratch.alloc_slice_copy(source)
    }

    pub fn copy_str(&self, source: &str) -> &str {
        self.scratch.alloc_str(source)
    }
}

/// The ABI of a direct native request call. `Args` is a generated Rust type,
/// so each argument travels in its typed slot and Rust owns its cleanup.
pub struct NativeCallFrame<'request, Args> {
    pub region: &'request RequestRegion,
    pub args: Args,
}

/// A plan constructed from the initialized application and proved by its
/// producer. Selection can borrow the request and must finish all guards
/// before execution. `None` runs the original application with the same input.
/// Once admitted, an error is final and cannot replay the request via fallback.
pub trait NativeRequestPlan: 'static {
    type Input<'request>
    where
        Self: 'request;

    fn select<'request>(&'request self, request: &'request Request) -> Option<Self::Input<'request>>;

    fn execute<'request>(
        &'request self,
        frame: NativeCallFrame<'_, Self::Input<'request>>,
    ) -> TransportResult<Response>;
}

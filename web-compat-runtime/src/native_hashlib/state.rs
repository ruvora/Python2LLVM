use super::Algorithm;
use crate::{Heap, RuntimeResult};
use sha2::digest::{DynDigest, ExtendableOutput, Update, XofReader};

#[derive(Clone)]
pub(super) enum DigestState {
    Fixed(Box<dyn DynDigest>),
    Shake128(sha3::Shake128),
    Shake256(sha3::Shake256),
    Blake2b(blake2b_simd::State),
    Blake2s(blake2s_simd::State),
}

pub(super) struct BlakeParameters<'a> {
    pub output: usize,
    pub key: &'a [u8],
    pub salt: &'a [u8],
    pub person: &'a [u8],
    pub fanout: u8,
    pub depth: u8,
    pub leaf_size: u32,
    pub node_offset: u64,
    pub node_depth: u8,
    pub inner_size: usize,
    pub last_node: bool,
}

impl BlakeParameters<'_> {
    pub fn state(&self, algorithm: Algorithm) -> DigestState {
        macro_rules! params {
            ($library:ident, $variant:ident) => {
                DigestState::$variant(
                    $library::Params::new()
                        .hash_length(self.output)
                        .key(self.key)
                        .salt(self.salt)
                        .personal(self.person)
                        .fanout(self.fanout)
                        .max_depth(self.depth)
                        .max_leaf_length(self.leaf_size)
                        .node_offset(self.node_offset)
                        .node_depth(self.node_depth)
                        .inner_hash_length(self.inner_size)
                        .last_node(self.last_node)
                        .to_state(),
                )
            };
        }
        match algorithm {
            Algorithm::Blake2b => params!(blake2b_simd, Blake2b),
            Algorithm::Blake2s => params!(blake2s_simd, Blake2s),
            _ => unreachable!("BLAKE2 parameters used for a different digest"),
        }
    }
}

impl DigestState {
    pub fn basic(algorithm: Algorithm) -> Self {
        fn fixed<T: DynDigest + Default + 'static>() -> DigestState {
            DigestState::Fixed(Box::new(T::default()))
        }
        match algorithm {
            Algorithm::Md5 => fixed::<md5::Md5>(),
            Algorithm::Sha1 => fixed::<sha1::Sha1>(),
            Algorithm::Sha224 => fixed::<sha2::Sha224>(),
            Algorithm::Sha256 => fixed::<sha2::Sha256>(),
            Algorithm::Sha384 => fixed::<sha2::Sha384>(),
            Algorithm::Sha512 => fixed::<sha2::Sha512>(),
            Algorithm::Sha3_224 => fixed::<sha3::Sha3_224>(),
            Algorithm::Sha3_256 => fixed::<sha3::Sha3_256>(),
            Algorithm::Sha3_384 => fixed::<sha3::Sha3_384>(),
            Algorithm::Sha3_512 => fixed::<sha3::Sha3_512>(),
            Algorithm::Shake128 => Self::Shake128(sha3::Shake128::default()),
            Algorithm::Shake256 => Self::Shake256(sha3::Shake256::default()),
            _ => unreachable!("BLAKE2 constructor requires checked parameters"),
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Fixed(state) => state.update(bytes),
            Self::Shake128(state) => state.update(bytes),
            Self::Shake256(state) => state.update(bytes),
            Self::Blake2b(state) => {
                state.update(bytes);
            }
            Self::Blake2s(state) => {
                state.update(bytes);
            }
        }
    }

    pub fn digest(&self, heap: &Heap, length: usize) -> RuntimeResult<Vec<u8>> {
        fn read_xof(
            heap: &Heap,
            mut reader: impl XofReader,
            length: usize,
        ) -> RuntimeResult<Vec<u8>> {
            let mut output = Vec::new();
            if output.try_reserve_exact(length).is_err() {
                return Err(super::memory_error(heap)?);
            }
            output.resize(length, 0);
            reader.read(&mut output);
            Ok(output)
        }
        match self {
            Self::Fixed(state) => Ok(state.box_clone().finalize().into_vec()),
            Self::Shake128(state) => read_xof(heap, state.clone().finalize_xof(), length),
            Self::Shake256(state) => read_xof(heap, state.clone().finalize_xof(), length),
            Self::Blake2b(state) => Ok(state.finalize().as_bytes().to_vec()),
            Self::Blake2s(state) => Ok(state.finalize().as_bytes().to_vec()),
        }
    }
}

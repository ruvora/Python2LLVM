//! Stateful libz resources. Input/output pointers are leased for one C call
//! sequence and cleared on every exit; zlib's own state is freed exactly once.
use super::*;

const Z_NEED_DICT: c_int = 2;
const Z_SYNC_FLUSH: c_int = 2;

struct IoLease(*mut ZStream);
impl Drop for IoLease {
    fn drop(&mut self) {
        // SAFETY: the owning Stream outlives this lease on every return path.
        unsafe {
            (*self.0).next_in = std::ptr::null();
            (*self.0).avail_in = 0;
            (*self.0).next_out = std::ptr::null_mut();
            (*self.0).avail_out = 0;
        }
    }
}

pub(crate) struct Compressor {
    stream: Option<Stream>,
    api: &'static Api,
}
impl std::fmt::Debug for Compressor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Compress")
            .field("open", &self.stream.is_some())
            .finish()
    }
}

impl Compressor {
    pub(in crate::native_zlib) fn new(
        api: &'static Api,
        level: c_int,
        method: c_int,
        wbits: c_int,
        memory: c_int,
        strategy: c_int,
        dictionary: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let mut stream = Stream::new(api.deflate_end);
        // SAFETY: initialization receives a stable, zeroed, owned C struct.
        let result = unsafe {
            (api.deflate_init)(
                stream.raw.get(),
                level,
                method,
                wbits,
                memory,
                strategy,
                (api.version)(),
                std::mem::size_of::<ZStream>() as c_int,
            )
        };
        if result == Z_STREAM_ERROR {
            return Err(Error::Value("Invalid initialization option"));
        }
        if result != Z_OK {
            return Err(stream.failure(
                result,
                "while creating compression object",
                "Out of memory while creating compression object",
            ));
        }
        stream.open = true;
        if let Some(dictionary) = dictionary {
            let length = c_uint::try_from(dictionary.len())
                .map_err(|_| Error::Value("dictionary is too large"))?;
            // SAFETY: libz copies this borrowed dictionary during the call.
            let result =
                unsafe { (api.deflate_dictionary)(stream.raw.get(), dictionary.as_ptr(), length) };
            if result != Z_OK {
                return Err(Error::Value("Invalid dictionary"));
            }
        }
        Ok(Self {
            stream: Some(stream),
            api,
        })
    }

    pub(in crate::native_zlib) fn compress(&mut self, input: &[u8]) -> Result<Vec<u8>, Error> {
        self.process(input, Z_NO_FLUSH, "while compressing data")
    }
    pub(in crate::native_zlib) fn flush(&mut self, mode: c_int) -> Result<Vec<u8>, Error> {
        if mode == Z_NO_FLUSH {
            return Ok(Vec::new());
        }
        let output = self.process(&[], mode, "while flushing")?;
        if mode == Z_FINISH {
            self.stream
                .take()
                .expect("finished live compressor")
                .finish(
                    "while finishing compression",
                    "Out of memory while flushing compression object",
                )?;
        }
        Ok(output)
    }
    fn process(&mut self, input: &[u8], mode: c_int, phase: &str) -> Result<Vec<u8>, Error> {
        let stream = self
            .stream
            .as_ref()
            .ok_or_else(|| Error::Zlib(format!("Error -2 {phase}: inconsistent stream state")))?;
        let raw = stream.raw.get();
        let _lease = IoLease(raw);
        let mut remaining = input;
        let mut output = Vec::new();
        loop {
            // SAFETY: pointers refer only to the input borrowed by this call.
            unsafe {
                if (*raw).avail_in == 0 && !remaining.is_empty() {
                    let (chunk, tail) = remaining.split_at(remaining.len().min(MAX_CHUNK));
                    (*raw).next_in = chunk.as_ptr();
                    (*raw).avail_in = chunk.len() as c_uint;
                    remaining = tail;
                }
            }
            reserve(&mut output, BUFFER_SIZE)?;
            let spare = output.spare_capacity_mut();
            let offered = spare.len().min(MAX_CHUNK);
            // SAFETY: output points into writable spare capacity; no heap or
            // Python callback is invoked while either buffer is borrowed.
            let (status, written, exhausted, out_left) = unsafe {
                (*raw).next_out = spare.as_mut_ptr().cast();
                (*raw).avail_out = offered as c_uint;
                let flush = if remaining.is_empty() {
                    mode
                } else {
                    Z_NO_FLUSH
                };
                let status = (self.api.deflate)(raw, flush);
                (
                    status,
                    offered - (*raw).avail_out as usize,
                    remaining.is_empty() && (*raw).avail_in == 0,
                    (*raw).avail_out,
                )
            };
            // SAFETY: libz initialized precisely the reported prefix.
            unsafe { output.set_len(output.len() + written) };
            if status == Z_STREAM_END {
                break;
            }
            if status != Z_OK && status != Z_BUF_ERROR {
                return Err(stream.failure(status, phase, "Out of memory while compressing data"));
            }
            if exhausted && out_left != 0 {
                break;
            }
            if status == Z_BUF_ERROR && written == 0 {
                return Err(stream.failure(status, phase, "Out of memory while compressing data"));
            }
        }
        Ok(output)
    }
    pub(in crate::native_zlib) fn copy(&self) -> Result<Self, Error> {
        let source = self.stream.as_ref().ok_or_else(|| {
            Error::Zlib(
                "Error -2 while copying compression object: inconsistent stream state".into(),
            )
        })?;
        let mut next = Stream::new(self.api.deflate_end);
        // SAFETY: zlib clones its private state into a fresh zeroed C struct.
        let status = unsafe { (self.api.deflate_copy)(next.raw.get(), source.raw.get()) };
        if status != Z_OK {
            return Err(source.failure(
                status,
                "while copying compression object",
                "Out of memory while copying compression object",
            ));
        }
        next.open = true;
        Ok(Self {
            stream: Some(next),
            api: self.api,
        })
    }
}

pub(crate) struct Inflater {
    stream: Option<Stream>,
    api: &'static Api,
    dictionary: Option<Vec<u8>>,
    pub(in crate::native_zlib) eof: bool,
}
impl std::fmt::Debug for Inflater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decompress")
            .field("open", &self.stream.is_some())
            .field("eof", &self.eof)
            .finish()
    }
}
pub(in crate::native_zlib) struct Inflated {
    pub output: Vec<u8>,
    pub consumed: usize,
}

impl Inflater {
    pub(in crate::native_zlib) fn new(
        api: &'static Api,
        wbits: c_int,
        dictionary: Option<Vec<u8>>,
    ) -> Result<Self, Error> {
        let mut stream = Stream::new(api.inflate_end);
        // SAFETY: libz checks its ABI before initializing the stable struct.
        let status = unsafe {
            (api.inflate_init)(
                stream.raw.get(),
                wbits,
                (api.version)(),
                std::mem::size_of::<ZStream>() as c_int,
            )
        };
        if status == Z_STREAM_ERROR {
            return Err(Error::Value("Invalid initialization option"));
        }
        if status != Z_OK {
            return Err(stream.failure(
                status,
                "while creating decompression object",
                "Out of memory while creating decompression object",
            ));
        }
        stream.open = true;
        if wbits < 0
            && let Some(dictionary) = dictionary.as_deref()
        {
            let length = c_uint::try_from(dictionary.len())
                .map_err(|_| Error::Value("dictionary is too large"))?;
            // SAFETY: the native decoder copies the preset dictionary.
            let result =
                unsafe { (api.inflate_dictionary)(stream.raw.get(), dictionary.as_ptr(), length) };
            if result != Z_OK {
                return Err(stream.failure(
                    result,
                    "while setting zdict",
                    "Out of memory while setting zdict",
                ));
            }
        }
        Ok(Self {
            stream: Some(stream),
            api,
            dictionary,
            eof: false,
        })
    }
    pub(in crate::native_zlib) fn is_open(&self) -> bool {
        self.stream.is_some()
    }
    pub(in crate::native_zlib) fn decompress(
        &mut self,
        input: &[u8],
        limit: Option<usize>,
    ) -> Result<Inflated, Error> {
        self.process(input, limit, Z_SYNC_FLUSH, "while decompressing data")
    }
    pub(in crate::native_zlib) fn flush(&mut self, input: &[u8]) -> Result<Inflated, Error> {
        if self.stream.is_none() {
            return Ok(Inflated {
                output: Vec::new(),
                consumed: 0,
            });
        }
        let result = if self.eof {
            Inflated {
                output: Vec::new(),
                consumed: 0,
            }
        } else {
            self.process(input, None, Z_FINISH, "while decompressing data")?
        };
        self.stream.take().unwrap().finish(
            "while finishing decompression",
            "Out of memory while flushing decompression object",
        )?;
        Ok(result)
    }
    fn process(
        &mut self,
        input: &[u8],
        limit: Option<usize>,
        mode: c_int,
        phase: &str,
    ) -> Result<Inflated, Error> {
        let stream = self
            .stream
            .as_ref()
            .ok_or_else(|| Error::Zlib(format!("Error -2 {phase}: inconsistent stream state")))?;
        if limit == Some(0) {
            return Ok(Inflated {
                output: Vec::new(),
                consumed: 0,
            });
        }
        let raw = stream.raw.get();
        let _lease = IoLease(raw);
        let mut remaining = input;
        let mut output = Vec::new();
        loop {
            // SAFETY: input is borrowed until this method and its lease end.
            unsafe {
                if (*raw).avail_in == 0 && !remaining.is_empty() {
                    let (chunk, tail) = remaining.split_at(remaining.len().min(MAX_CHUNK));
                    (*raw).next_in = chunk.as_ptr();
                    (*raw).avail_in = chunk.len() as c_uint;
                    remaining = tail;
                }
            }
            let allowance = limit
                .map(|limit| limit - output.len())
                .unwrap_or(BUFFER_SIZE)
                .min(BUFFER_SIZE);
            if allowance == 0 {
                break;
            }
            reserve(&mut output, allowance)?;
            let spare = output.spare_capacity_mut();
            let offered = spare.len().min(allowance).min(MAX_CHUNK);
            // SAFETY: both bounded buffer windows are valid for this C call.
            let (status, written, exhausted, out_left) = unsafe {
                (*raw).next_out = spare.as_mut_ptr().cast();
                (*raw).avail_out = offered as c_uint;
                let status = (self.api.inflate)(raw, mode);
                (
                    status,
                    offered - (*raw).avail_out as usize,
                    remaining.is_empty() && (*raw).avail_in == 0,
                    (*raw).avail_out,
                )
            };
            // SAFETY: the exact output prefix was initialized by libz.
            unsafe { output.set_len(output.len() + written) };
            if status == Z_NEED_DICT
                && let Some(dictionary) = self.dictionary.as_deref()
            {
                let length = c_uint::try_from(dictionary.len())
                    .map_err(|_| Error::Value("dictionary is too large"))?;
                // SAFETY: dictionary bytes remain borrowed during this call.
                let status =
                    unsafe { (self.api.inflate_dictionary)(raw, dictionary.as_ptr(), length) };
                if status != Z_OK {
                    return Err(stream.failure(
                        status,
                        "while setting zdict",
                        "Out of memory while setting zdict",
                    ));
                }
                continue;
            }
            if status == Z_STREAM_END {
                self.eof = true;
                break;
            }
            if status != Z_OK && status != Z_BUF_ERROR {
                return Err(stream.failure(
                    status,
                    phase,
                    "Out of memory while decompressing data",
                ));
            }
            if limit.is_some_and(|limit| output.len() == limit)
                || exhausted && out_left != 0
                || status == Z_BUF_ERROR && written == 0
            {
                break;
            }
        }
        // SAFETY: raw is live and its unread count is inspected before lease cleanup.
        let consumed = input.len() - remaining.len() - unsafe { (*raw).avail_in as usize };
        Ok(Inflated { output, consumed })
    }
    pub(in crate::native_zlib) fn copy(&self) -> Result<Self, Error> {
        let source = self.stream.as_ref().ok_or_else(|| {
            Error::Zlib(
                "Error -2 while copying decompression object: inconsistent stream state".into(),
            )
        })?;
        let mut next = Stream::new(self.api.inflate_end);
        // SAFETY: the fresh destination takes an independent native state copy.
        let status = unsafe { (self.api.inflate_copy)(next.raw.get(), source.raw.get()) };
        if status != Z_OK {
            return Err(source.failure(
                status,
                "while copying decompression object",
                "Out of memory while copying decompression object",
            ));
        }
        next.open = true;
        Ok(Self {
            stream: Some(next),
            api: self.api,
            dictionary: self.dictionary.clone(),
            eof: self.eof,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_sync_full_block_flushes_and_copies_keep_stream_history() {
        let api = api().unwrap();
        for mode in [0, 1, 2, 3, 5] {
            let mut stream = Compressor::new(api, 6, 8, -15, 8, 0, None).unwrap();
            let mut prefix = stream.compress(b"alpha").unwrap();
            prefix.extend(stream.flush(mode).unwrap());
            let mut copy = stream.copy().unwrap();
            let mut first = prefix.clone();
            first.extend(stream.compress(b"beta").unwrap());
            first.extend(stream.flush(4).unwrap());
            let mut second = prefix;
            second.extend(copy.compress(b"gamma").unwrap());
            second.extend(copy.flush(4).unwrap());
            assert_eq!(api.decompress(&first, -15, 16).unwrap(), b"alphabeta");
            assert_eq!(api.decompress(&second, -15, 16).unwrap(), b"alphagamma");
            assert!(stream.flush(0).unwrap().is_empty());
            assert!(matches!(stream.compress(b"x"), Err(Error::Zlib(_))));
        }
    }

    #[test]
    fn real_bounded_inflate_copy_and_preset_dictionary_roundtrip() {
        let api = api().unwrap();
        let encoded = api.compress(b"alphabeta", 6, 15).unwrap();
        let mut stream = Inflater::new(api, 15, None).unwrap();
        let prefix = stream.decompress(&encoded, Some(1)).unwrap();
        assert_eq!(prefix.output, b"a");
        let mut copy = stream.copy().unwrap();
        let first = stream.flush(&encoded[prefix.consumed..]).unwrap();
        let second = copy.flush(&encoded[prefix.consumed..]).unwrap();
        assert_eq!(first.output, b"lphabeta");
        assert_eq!(first.output, second.output);
        assert!(stream.eof);
        assert!(!stream.is_open());
        let dictionary = b"alphabet-prefix";
        let mut stream = Compressor::new(api, 6, 8, 15, 8, 0, Some(dictionary)).unwrap();
        let mut encoded = stream.compress(b"alphabet-prefix-body").unwrap();
        encoded.extend(stream.flush(4).unwrap());
        let mut decoder = Inflater::new(api, 15, Some(dictionary.to_vec())).unwrap();
        assert_eq!(
            decoder.decompress(&encoded, None).unwrap().output,
            b"alphabet-prefix-body"
        );
        assert!(decoder.eof);
    }
}

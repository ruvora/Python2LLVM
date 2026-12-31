use super::*;

impl FunctionEmitter<'_> {
    pub(super) unsafe fn checked_startup_environment(&self, read: &crate::hir::StartupEnvironment)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let mut key = read.key.as_bytes().to_vec();
        key.push(0);
        let key = llvm.immutable_bytes_global(c"environment.key", &key, 1);
        let (fallback, length) = match &read.default {
            Some(text) => {
                let mut bytes = text.as_bytes().to_vec();
                bytes.push(0);
                (llvm.immutable_bytes_global(c"environment.default", &bytes, 1), text.len())
            }
            None => (LLVMConstNull(llvm.ptr()), 0),
        };
        let ty = read.result();
        let required = llvm.c_int(32, i64::from(read.required));
        let length = llvm.c_int(64, length as i64);
        let mut args = [llvm.ptr(), llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(32)];
        if matches!(ty, Ty::Int | Ty::Bool) {
            let mut scalar_args = args.to_vec();
            scalar_args.push(llvm.int(32));
            let check = llvm.define(c"pyr_service_environment_scalar", llvm.int(32), &mut scalar_args, false, false);
            let truth = llvm.c_int(32, i64::from(ty == Ty::Bool));
            let status = llvm.call(check, &mut [self.io_count_out, key, fallback, length, required, truth]);
            let integer = llvm.load(&Ty::Int, self.io_count_out);
            let scalar = if ty == Ty::Bool {
                llvm.icmp(Int::LLVMIntNE, integer, llvm.c_int(64, 0))
            } else { integer };
            return (scalar, status);
        }
        let check = llvm.define(c"pyr_service_environment_text", llvm.int(32), &mut args, false, false);
        let status = llvm.call(check, &mut [self.string_out, key, fallback, length, required]);
        let text = llvm.load(&Ty::Str, self.string_out);
        if ty == Ty::Str {
            (text, status)
        } else {
            let present = llvm.icmp(Int::LLVMIntNE, llvm.extract(text, 0), LLVMConstNull(llvm.ptr()));
            let optional = llvm.choose(present, llvm.pack_optional(&ty, text), LLVMConstNull(llvm.value_type(&ty)));
            (optional, status)
        }
    }

    pub(super) unsafe fn checked_native_io(&self, kind: IoKind, args: &[ValueId])
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let result = kind.result();
        let mut types = vec![llvm.ptr()];
        let out = if result == Ty::Bytes { self.bytes_out } else { self.io_count_out };
        let mut values = vec![out];
        for (&value, ty) in args.iter().zip(kind.params()) {
            let value = self.values[value.0];
            if *ty == Ty::Bytes {
                types.extend([llvm.ptr(), llvm.int(64)]);
                values.extend([llvm.extract(value, 0), llvm.extract(value, 1)]);
            } else if *ty == Ty::List(ListElement::ByteArray) {
                types.push(llvm.ptr());
                values.push(value);
            } else {
                types.push(llvm.int(64));
                values.push(value);
            }
        }
        let symbol = match kind {
            IoKind::ReadFile => c"pyr_native_io_read_file",
            IoKind::WriteNewFile => c"pyr_native_io_write_new_file",
            IoKind::TcpExchange => c"pyr_native_io_tcp_exchange",
            IoKind::TcpReadInto => c"pyr_native_tcp_read_into",
            IoKind::TcpReceive | IoKind::AwaitTcpReceive => c"pyr_native_tcp_receive",
            IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite | IoKind::AwaitHttpSleep => unreachable!("HTTP awaits require a host export"),
        };
        let operation = llvm.define(symbol, llvm.int(32), &mut types, false, false);
        let status = llvm.call(operation, &mut values);
        (llvm.load(&result, out), status)
    }
}

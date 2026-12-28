use super::*;

impl FunctionEmitter<'_> {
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

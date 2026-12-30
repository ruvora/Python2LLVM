use super::*;

pub(super) const BYTES_OWNER: usize = 2;

impl Module {
    pub(super) unsafe fn bytes_literal(&self, data: &[u8]) -> LLVMValueRef {
        let storage = if data.is_empty() { &[0][..] } else { data };
        let address = self.immutable_bytes_global(c"bytes.literal", storage, 1);
        self.pack(self.value_type(&Ty::Bytes),
            &[address, self.c_int(64, data.len() as i64), LLVMConstNull(self.ptr())])
    }

    unsafe fn byte_at(&self, address: LLVMValueRef, mut index: LLVMValueRef) -> LLVMValueRef {
        LLVMBuildGEP2(self.builder, self.int(8), address, &mut index, 1, c"bytes.address".as_ptr())
    }

    pub(super) unsafe fn bytes_index(
        &self, view: LLVMValueRef, index: LLVMValueRef,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let length = self.extract(view, 1);
        let index = self.normalize_signed_index(index, length);
        let valid = self.icmp(Int::LLVMIntULT, index, length);
        let data = self.extract(view, 0);
        // The load always has a valid address, including the failed edge.
        let empty = self.immutable_bytes_global(c"bytes.index.sentinel", &[0], 1);
        let address = self.choose(valid, self.byte_at(data, index), empty);
        let byte = LLVMBuildLoad2(self.builder, self.int(8), address, c"bytes.element".as_ptr());
        let result = LLVMBuildZExt(self.builder, byte, self.int(64), c"bytes.index".as_ptr());
        let status = self.choose(valid, self.c_int(32, 0), self.status(Fault::Index));
        (result, status)
    }

    pub(super) unsafe fn bytes_slice(
        &self, view: LLVMValueRef, lower: LLVMValueRef, upper: LLVMValueRef, step: u8,
    ) -> (LLVMValueRef, LLVMValueRef) {
        if step == 0 {
            return (self.bytes_literal(&[]), self.status(Fault::Value));
        }
        let length = self.extract(view, 1);
        let start = self.clamp_slice_bound(lower, length);
        let end = self.clamp_slice_bound(upper, length);
        let size = LLVMBuildSub(self.builder, end, start, c"bytes.slice.extent".as_ptr());
        let size = self.choose(self.icmp(Int::LLVMIntULT, start, end), size, self.c_int(64, 0));
        let address = self.byte_at(self.extract(view, 0), start);
        let empty = self.immutable_bytes_global(c"bytes.slice.empty", &[0], 1);
        let address = self.choose(self.icmp(Int::LLVMIntNE, size, self.c_int(64, 0)), address, empty);
        (self.pack(self.value_type(&Ty::Bytes), &[address, size, self.extract(view, BYTES_OWNER)]),
            self.c_int(32, 0))
    }

    pub(super) unsafe fn bytes_compare(
        &self, op: Binary, left: LLVMValueRef, right: LLVMValueRef,
    ) -> LLVMValueRef {
        let left_len = self.extract(left, 1);
        let right_len = self.extract(right, 1);
        let same_length = self.icmp(Int::LLVMIntEQ, left_len, right_len);
        let count = self.choose(same_length, left_len, self.c_int(64, 0));
        let compare = self.define(
            c"memcmp", self.int(32), &mut [self.ptr(), self.ptr(), self.int(64)], false, false,
        );
        let result = self.call(compare, &mut [self.extract(left, 0), self.extract(right, 0), count]);
        let same_bytes = self.icmp(Int::LLVMIntEQ, result, self.c_int(32, 0));
        let equal = LLVMBuildAnd(self.builder, same_bytes, same_length, c"bytes.equal".as_ptr());
        if op == Binary::Eq { equal } else { LLVMBuildNot(self.builder, equal, c"bytes.different".as_ptr()) }
    }
}

impl FunctionEmitter<'_> {
    pub(super) unsafe fn checked_bytes(&self, operation: &Fallible) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        if let Fallible::BytesBase64(input) = operation {
            let input = self.values[input.0];
            let encode = llvm.define(c"pyr_native_bytes_base64", llvm.int(32),
                &mut [llvm.ptr(), llvm.ptr(), llvm.int(64)], false, false);
            let status = llvm.call(encode, &mut [
                self.bytes_out, llvm.extract(input, 0), llvm.extract(input, 1),
            ]);
            return (llvm.load(&Ty::Bytes, self.bytes_out), status);
        }
        let (left, left_len, right, right_len) = match operation {
            Fallible::BytesConcat(left, right) => {
                let left = self.values[left.0];
                let right = self.values[right.0];
                (llvm.extract(left, 0), llvm.extract(left, 1),
                    llvm.extract(right, 0), llvm.extract(right, 1))
            }
            Fallible::BytesFromArray(array) => {
                let array = self.values[array.0];
                let data = LLVMBuildLoad2(llvm.builder, llvm.ptr(), llvm.list_field(array, 0),
                    c"bytearray.data".as_ptr());
                (data, llvm.list_len(array), LLVMConstNull(llvm.ptr()), llvm.c_int(64, 0))
            }
            _ => unreachable!("verified bytes allocation"),
        };
        let create = llvm.define(c"pyr_native_bytes_concat", llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.int(64)], false, false);
        let status = llvm.call(create, &mut [self.bytes_out, left, left_len, right, right_len]);
        (llvm.load(&Ty::Bytes, self.bytes_out), status)
    }
}

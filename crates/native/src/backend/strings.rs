use super::*;
use crate::mir::string::StringLiteral;

pub(super) const STRING_OWNER: usize = 4;

impl Module {
    pub(super) unsafe fn string_abi(&self, repr: Representation, owned: bool) -> LLVMTypeRef {
        let mut fields = vec![self.ptr(), self.int(64), self.int(64)];
        if repr == Representation::Carrier {
            fields.push(self.int(64));
        }
        if owned {
            fields.push(self.ptr());
        }
        self.aggregate(&mut fields)
    }

    pub(super) unsafe fn string_fields(&self, value: LLVMValueRef) -> [LLVMValueRef; 4] {
        [
            self.extract(value, 0),
            self.extract(value, 1),
            self.extract(value, 2),
            self.extract(value, 3),
        ]
    }

    pub(super) unsafe fn pack_string_abi(
        &self,
        value: LLVMValueRef,
        repr: Representation,
        owned: bool,
    ) -> LLVMValueRef {
        let [data, length, kind, auxiliary] = self.string_fields(value);
        let mut fields = vec![data, length];
        if repr == Representation::Carrier {
            fields.push(kind);
        }
        fields.push(auxiliary);
        if owned {
            fields.push(self.extract(value, STRING_OWNER));
        }
        self.pack(self.string_abi(repr, owned), &fields)
    }

    pub(super) unsafe fn unpack_string_abi(
        &self,
        value: LLVMValueRef,
        repr: Representation,
        owner: Option<LLVMValueRef>,
    ) -> LLVMValueRef {
        let data = self.extract(value, 0);
        let length = self.extract(value, 1);
        let (kind, auxiliary, owner_index) = match repr.kind() {
            Some(kind) => (self.c_int(64, kind), self.extract(value, 2), 3),
            None => (self.extract(value, 2), self.extract(value, 3), 4),
        };
        let owner = owner.unwrap_or_else(|| self.extract(value, owner_index));
        self.pack(
            self.value_type(&Ty::Str),
            &[data, length, kind, auxiliary, owner],
        )
    }

    pub(super) unsafe fn immutable_bytes_global(&self, name: &CStr, data: &[u8], align: u32) -> LLVMValueRef {
        let bytes = LLVMConstStringInContext2(self.context, data.as_ptr().cast(), data.len(), 1);
        let pointer = LLVMAddGlobal(self.module, LLVMTypeOf(bytes), name.as_ptr());
        LLVMSetInitializer(pointer, bytes);
        LLVMSetGlobalConstant(pointer, 1);
        LLVMSetAlignment(pointer, align);
        LLVMSetUnnamedAddress(pointer, llvm_sys::LLVMUnnamedAddr::LLVMGlobalUnnamedAddr);
        LLVMSetLinkage(pointer, LLVMLinkage::LLVMPrivateLinkage);
        pointer
    }

    unsafe fn literal_descriptor(
        &self,
        payload: LLVMValueRef,
        length: LLVMValueRef,
        kind: LLVMValueRef,
        auxiliary: LLVMValueRef,
    ) -> LLVMValueRef {
        let view = self.value_type(&Ty::Str);
        let storage = self.aggregate(&mut [view, LLVMTypeOf(payload)]);
        let global = LLVMAddGlobal(self.module, storage, c"string.literal.with.view".as_ptr());
        let mut indices = [self.c_int(32, 0), self.c_int(32, 1)];
        let data = LLVMConstInBoundsGEP2(storage, global, indices.as_mut_ptr(), 2);
        let mut fields = [data, length, kind, auxiliary, LLVMConstNull(self.ptr())];
        let descriptor = LLVMConstNamedStruct(view, fields.as_mut_ptr(), fields.len() as u32);
        let mut fields = [descriptor, payload];
        LLVMSetInitializer(global, LLVMConstNamedStruct(storage, fields.as_mut_ptr(), 2));
        LLVMSetGlobalConstant(global, 1);
        LLVMSetAlignment(global, 8);
        LLVMSetUnnamedAddress(global, llvm_sys::LLVMUnnamedAddr::LLVMGlobalUnnamedAddr);
        LLVMSetLinkage(global, LLVMLinkage::LLVMPrivateLinkage);
        descriptor
    }

    pub(super) unsafe fn string_literal(&self, literal: &StringLiteral) -> LLVMValueRef {
        let repr = literal.representation;
        let length = self.c_int(64, literal.length as i64);
        let bytes = self.c_int(64, literal.bytes.len() as i64);
        let kind = self.c_int(64, repr.kind().expect("verified string literal"));
        if self.literal_descriptors && repr != Representation::Indexed {
            let body = if literal.bytes.is_empty() { &[0][..] } else { &literal.bytes };
            let payload = LLVMConstStringInContext2(self.context, body.as_ptr().cast(), body.len(), 1);
            return self.literal_descriptor(payload, length, kind, bytes);
        }
        let pointer = if literal.bytes.is_empty() {
            self.empty_string_data()
        } else {
            let align = if let Representation::Fixed(width) = repr {
                width as u32
            } else {
                1
            };
            self.immutable_bytes_global(c"string.literal", &literal.bytes, align)
        };
        let (data, auxiliary) = if repr == Representation::Indexed {
            let offset_width = if literal.bytes.len() <= u32::MAX as usize {
                4
            } else {
                8
            };
            let offsets: Vec<_> = literal
                .offsets
                .iter()
                .flat_map(|value| value.to_le_bytes().into_iter().take(offset_width))
                .collect();
            let index =
                self.immutable_bytes_global(c"string.index.offsets", &offsets, offset_width as u32);
            let ty = self.aggregate(&mut [
                self.ptr(),
                self.ptr(),
                self.int(64),
                self.int(64),
                self.int(64),
            ]);
            let mut fields = [
                pointer,
                index,
                length,
                bytes,
                self.c_int(64, offset_width as i64),
            ];
            let payload = LLVMConstNamedStruct(ty, fields.as_mut_ptr(), fields.len() as u32);
            if self.literal_descriptors {
                return self.literal_descriptor(payload, length, kind, self.c_int(64, 0));
            }
            let root = LLVMAddGlobal(self.module, ty, c"string.index.root".as_ptr());
            LLVMSetInitializer(root, payload);
            LLVMSetGlobalConstant(root, 1);
            LLVMSetAlignment(root, 8);
            LLVMSetLinkage(root, LLVMLinkage::LLVMPrivateLinkage);
            (root, self.c_int(64, 0))
        } else {
            (pointer, bytes)
        };
        self.pack(
            self.value_type(&Ty::Str),
            &[data, length, kind, auxiliary, LLVMConstNull(self.ptr())],
        )
    }

    unsafe fn empty_string_data(&self) -> LLVMValueRef {
        let global = LLVMGetNamedGlobal(self.module, c"native.empty.string".as_ptr());
        if !global.is_null() {
            return global;
        }
        let global = LLVMAddGlobal(self.module, self.int(8), c"native.empty.string".as_ptr());
        LLVMSetInitializer(global, self.c_int(8, 0));
        LLVMSetGlobalConstant(global, 1);
        LLVMSetLinkage(global, LLVMLinkage::LLVMPrivateLinkage);
        global
    }

    unsafe fn unit(
        &self,
        data: LLVMValueRef,
        bytes: LLVMValueRef,
        repr: Representation,
    ) -> LLVMValueRef {
        if repr == Representation::Utf8 {
            let from = LLVMGetInsertBlock(self.builder);
            let parent = Callee {
                function: LLVMGetBasicBlockParent(from),
                signature: null_mut(),
            };
            let arms = [
                c"utf8.unit.one",
                c"utf8.unit.two",
                c"utf8.unit.three",
                c"utf8.unit.four",
            ]
            .map(|name| self.block(parent, name));
            let done = self.block(parent, c"utf8.unit.done");
            let switch = LLVMBuildSwitch(self.builder, bytes, arms[3], 3);
            for (i, &arm) in arms[..3].iter().enumerate() {
                LLVMAddCase(switch, self.c_int(64, i as i64 + 1), arm);
            }
            let mut results = Vec::with_capacity(4);
            for (i, (&arm, mask)) in arms.iter().zip([0x7f, 0x1f, 0xf, 0x7]).enumerate() {
                self.at(arm);
                let first = LLVMBuildLoad2(self.builder, self.int(8), data, c"".as_ptr());
                let first = LLVMBuildZExt(self.builder, first, self.int(32), c"".as_ptr());
                let mut point =
                    LLVMBuildAnd(self.builder, first, self.c_int(32, mask), c"".as_ptr());
                for j in 1..=i {
                    let ptr = LLVMBuildGEP2(
                        self.builder,
                        self.int(8),
                        data,
                        &mut [self.c_int(64, j as i64)][0],
                        1,
                        c"".as_ptr(),
                    );
                    let byte = LLVMBuildLoad2(self.builder, self.int(8), ptr, c"".as_ptr());
                    let byte = LLVMBuildZExt(self.builder, byte, self.int(32), c"".as_ptr());
                    let byte = LLVMBuildAnd(self.builder, byte, self.c_int(32, 63), c"".as_ptr());
                    point = LLVMBuildOr(
                        self.builder,
                        LLVMBuildShl(self.builder, point, self.c_int(32, 6), c"".as_ptr()),
                        byte,
                        c"".as_ptr(),
                    );
                }
                results.push(point);
                self.go(done);
            }
            self.at(done);
            let result = LLVMBuildPhi(self.builder, self.int(32), c"utf8.unit.scalar".as_ptr());
            LLVMAddIncoming(result, results.as_mut_ptr(), arms.to_vec().as_mut_ptr(), 4);
            return result;
        }
        let bits = (repr.kind().unwrap() as u32 & 7) * 8;
        let read = LLVMBuildLoad2(self.builder, self.int(bits), data, c"".as_ptr());
        LLVMSetAlignment(read, 1);
        if bits == 32 {
            read
        } else {
            LLVMBuildZExt(self.builder, read, self.int(32), c"".as_ptr())
        }
    }

    pub(super) unsafe fn string_compare(
        &self,
        op: Binary,
        a: LLVMValueRef,
        b: LLVMValueRef,
        left: Representation,
        right: Representation,
    ) -> LLVMValueRef {
        let [ap, al, ak, ax] = self.string_fields(a);
        let [bp, bl, bk, bx] = self.string_fields(b);
        let function = self.define(
            c"pyr_native_string_compare",
            self.int(32),
            &mut [
                self.ptr(),
                self.int(64),
                self.int(64),
                self.int(64),
                self.ptr(),
                self.int(64),
                self.int(64),
                self.int(64),
                self.int(32),
            ],
            false,
            false,
        );
        let equal = matches!(op, Binary::Eq | Binary::Ne);
        let mut args = [
            ap,
            al,
            ak,
            ax,
            bp,
            bl,
            bk,
            bx,
            self.c_int(32, i64::from(equal)),
        ];
        let can_read_unit = |repr: Representation| repr.fixed() || repr == Representation::Utf8;
        if equal && can_read_unit(left) && can_read_unit(right) {
            let parent = LLVMGetBasicBlockParent(LLVMGetInsertBlock(self.builder));
            let active = Callee {
                function: parent,
                signature: null_mut(),
            };
            let from = LLVMGetInsertBlock(self.builder);
            let size_matches = self.block(active, c"string.equal.length");
            let unit = self.block(active, c"string.equal.unit");
            let many = self.block(active, c"string.equal.sequence");
            let done = self.block(active, c"string.equal.done");
            self.branch(self.icmp(Int::LLVMIntEQ, al, bl), size_matches, done);
            self.at(size_matches);
            self.branch(self.icmp(Int::LLVMIntEQ, al, self.c_int(64, 1)), unit, many);
            self.at(unit);
            let matched = self.icmp(
                Int::LLVMIntEQ,
                self.unit(ap, ax, left),
                self.unit(bp, bx, right),
            );
            let unit_end = LLVMGetInsertBlock(self.builder);
            self.go(done);
            self.at(many);
            let compared = self.call(function, &mut args);
            let matched_many = self.icmp(Int::LLVMIntEQ, compared, self.c_int(32, 0));
            self.go(done);
            self.at(done);
            let result = LLVMBuildPhi(self.builder, self.int(1), c"string.equal".as_ptr());
            LLVMAddIncoming(
                result,
                [self.c_int(1, 0), matched, matched_many].as_mut_ptr(),
                [from, unit_end, many].as_mut_ptr(),
                3,
            );
            return if op == Binary::Eq {
                result
            } else {
                LLVMBuildNot(self.builder, result, c"".as_ptr())
            };
        }
        let result = self.call(function, &mut args);
        let predicate = match op {
            Binary::Eq => Int::LLVMIntEQ,
            Binary::Ne => Int::LLVMIntNE,
            Binary::Lt => Int::LLVMIntSLT,
            Binary::Le => Int::LLVMIntSLE,
            Binary::Gt => Int::LLVMIntSGT,
            Binary::Ge => Int::LLVMIntSGE,
            _ => unreachable!("verified string comparison"),
        };
        self.icmp(predicate, result, self.c_int(32, 0))
    }

    pub(super) unsafe fn normalize_signed_index(
        &self,
        bound: LLVMValueRef,
        length: LLVMValueRef,
    ) -> LLVMValueRef {
        let add = LLVMBuildAdd(self.builder, bound, length, c"".as_ptr());
        self.choose(
            self.icmp(Int::LLVMIntSLT, bound, self.c_int(64, 0)),
            add,
            bound,
        )
    }

    pub(super) unsafe fn clamp_slice_bound(&self, bound: LLVMValueRef, length: LLVMValueRef) -> LLVMValueRef {
        let bound = self.normalize_signed_index(bound, length);
        let zero = self.c_int(64, 0);
        let a = self.choose(self.icmp(Int::LLVMIntSLT, bound, zero), zero, bound);
        self.choose(self.icmp(Int::LLVMIntUGT, a, length), length, a)
    }

    unsafe fn utf8_window(
        &self,
        data: LLVMValueRef,
        total: LLVMValueRef,
        bytes: LLVMValueRef,
        start: LLVMValueRef,
        len: LLVMValueRef,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let int = self.int(64);
        let helper = self.utf8_offset();
        let first = self.call(helper, &mut [data, total, bytes, start]);
        let mut first_offset = first;
        let pointer = LLVMBuildGEP2(
            self.builder,
            self.int(8),
            data,
            &mut first_offset,
            1,
            c"".as_ptr(),
        );
        let remaining = LLVMBuildSub(self.builder, total, start, c"".as_ptr());
        let remaining_bytes = LLVMBuildSub(self.builder, bytes, first, c"".as_ptr());
        let from = LLVMGetInsertBlock(self.builder);
        let parent = Callee {
            function: LLVMGetBasicBlockParent(from),
            signature: null_mut(),
        };
        let sub = self.block(parent, c"utf8.subwindow");
        let end = self.block(parent, c"utf8.suffix");
        self.branch(self.icmp(Int::LLVMIntEQ, len, remaining), end, sub);
        self.at(sub);
        let small = self.call(helper, &mut [pointer, remaining, remaining_bytes, len]);
        self.go(end);
        self.at(end);
        let size = LLVMBuildPhi(self.builder, int, c"utf8.window.bytes".as_ptr());
        LLVMAddIncoming(
            size,
            [remaining_bytes, small].as_mut_ptr(),
            [from, sub].as_mut_ptr(),
            2,
        );
        (pointer, size)
    }

    unsafe fn utf8_offset(&self) -> Callee {
        let int = self.int(64);
        let helper = self.define(
            c"pyr_native_utf8_offset",
            int,
            &mut [self.ptr(), int, int, int],
            false,
            false,
        );
        self.string_read_only(helper);
        helper
    }

    unsafe fn string_read_only(&self, helper: Callee) {
        // These helpers only read a bounded, validated UTF-8 argument.
        // LLVM 19 MemoryEffects uses Ref=1 in the low two bits for ArgMem.
        for (attr, argument) in [(c"memory", 1), (c"willreturn", 0), (c"nounwind", 0)] {
            let id = LLVMGetEnumAttributeKindForName(attr.as_ptr(), attr.to_bytes().len());
            assert_ne!(id, 0);
            LLVMAddAttributeAtIndex(
                helper.function,
                u32::MAX,
                LLVMCreateEnumAttribute(self.context, id, argument),
            );
        }
    }

    unsafe fn utf8_last_view(&self, source: LLVMValueRef, nonempty: LLVMValueRef) -> LLVMValueRef {
        let from = LLVMGetInsertBlock(self.builder);
        let parent = Callee {
            function: LLVMGetBasicBlockParent(from),
            signature: null_mut(),
        };
        let scan = self.block(parent, c"utf8.last.scan");
        let found = self.block(parent, c"utf8.last.boundary");
        let done = self.block(parent, c"utf8.last.done");
        let int = self.int(64);
        let [data, _, kind, bytes] = self.string_fields(source);
        let one = self.c_int(64, 1);
        let last = LLVMBuildSub(self.builder, bytes, one, c"".as_ptr());
        self.branch(nonempty, scan, done);
        self.at(scan);
        let offset = LLVMBuildPhi(self.builder, int, c"utf8.last.offset".as_ptr());
        let mut byte_offset = offset;
        let address = LLVMBuildGEP2(
            self.builder,
            self.int(8),
            data,
            &mut byte_offset,
            1,
            c"".as_ptr(),
        );
        let byte = LLVMBuildLoad2(
            self.builder,
            self.int(8),
            address,
            c"utf8.last.byte".as_ptr(),
        );
        let masked = LLVMBuildAnd(self.builder, byte, self.c_int(8, 0xc0), c"".as_ptr());
        let previous = LLVMBuildSub(self.builder, offset, one, c"".as_ptr());
        LLVMAddIncoming(
            offset,
            [last, previous].as_mut_ptr(),
            [from, scan].as_mut_ptr(),
            2,
        );
        self.branch(
            self.icmp(Int::LLVMIntEQ, masked, self.c_int(8, 0x80)),
            scan,
            found,
        );
        self.at(found);
        let width = LLVMBuildSub(self.builder, bytes, offset, c"".as_ptr());
        self.go(done);
        self.at(done);
        let pointer_result = LLVMBuildPhi(self.builder, self.ptr(), c"utf8.last.data".as_ptr());
        let encoded_width = LLVMBuildPhi(self.builder, int, c"utf8.last.bytes".as_ptr());
        LLVMAddIncoming(
            pointer_result,
            [self.empty_string_data(), address].as_mut_ptr(),
            [from, found].as_mut_ptr(),
            2,
        );
        LLVMAddIncoming(
            encoded_width,
            [self.c_int(64, 0), width].as_mut_ptr(),
            [from, found].as_mut_ptr(),
            2,
        );
        let length = LLVMBuildZExt(self.builder, nonempty, int, c"".as_ptr());
        let owner = self.choose(
            nonempty,
            self.extract(source, STRING_OWNER),
            LLVMConstNull(self.ptr()),
        );
        self.pack(
            self.value_type(&Ty::Str),
            &[pointer_result, length, kind, encoded_width, owner],
        )
    }

    unsafe fn utf8_cursor_view(
        &self,
        source: LLVMValueRef,
        index: LLVMValueRef,
        valid: LLVMValueRef,
        cursor: (LLVMValueRef, LLVMValueRef),
    ) -> LLVMValueRef {
        let from = LLVMGetInsertBlock(self.builder);
        let parent = Callee {
            function: LLVMGetBasicBlockParent(from),
            signature: null_mut(),
        };
        let check = self.block(parent, c"utf8.cursor.check");
        let seek = self.block(parent, c"utf8.cursor.seek");
        let update = self.block(parent, c"utf8.cursor.update");
        let done = self.block(parent, c"utf8.cursor.result");
        let int = self.int(64);
        let one = self.c_int(64, 1);
        let [data, length, kind, bytes] = self.string_fields(source);
        self.branch(valid, check, done);
        self.at(check);
        let previous = LLVMBuildLoad2(self.builder, int, cursor.0, c"utf8.previous.index".as_ptr());
        let next = LLVMBuildAdd(self.builder, previous, one, c"".as_ptr());
        let cached = LLVMBuildLoad2(self.builder, int, cursor.1, c"utf8.cached.offset".as_ptr());
        self.branch(self.icmp(Int::LLVMIntEQ, next, index), update, seek);
        self.at(seek);
        let offset = self.call(self.utf8_offset(), &mut [data, length, bytes, index]);
        self.go(update);
        self.at(update);
        let start = LLVMBuildPhi(self.builder, int, c"utf8.cursor.start".as_ptr());
        LLVMAddIncoming(
            start,
            [cached, offset].as_mut_ptr(),
            [check, seek].as_mut_ptr(),
            2,
        );
        let mut byte_offset = start;
        let pointer = LLVMBuildGEP2(
            self.builder,
            self.int(8),
            data,
            &mut byte_offset,
            1,
            c"".as_ptr(),
        );
        let first = LLVMBuildLoad2(
            self.builder,
            self.int(8),
            pointer,
            c"utf8.cursor.lead".as_ptr(),
        );
        let mut width = one;
        for threshold in [0x80, 0xe0, 0xf0] {
            let progresses = self.icmp(Int::LLVMIntUGE, first, self.c_int(8, threshold));
            let progresses = LLVMBuildZExt(self.builder, progresses, int, c"".as_ptr());
            width = LLVMBuildAdd(self.builder, width, progresses, c"".as_ptr());
        }
        let next = LLVMBuildAdd(self.builder, start, width, c"".as_ptr());
        LLVMBuildStore(self.builder, index, cursor.0);
        LLVMBuildStore(self.builder, next, cursor.1);
        let ty = self.value_type(&Ty::Str);
        let view = self.pack(
            ty,
            &[
                pointer,
                one,
                kind,
                width,
                self.extract(source, STRING_OWNER),
            ],
        );
        self.go(done);
        self.at(done);
        let result = LLVMBuildPhi(self.builder, ty, c"utf8.cursor.view".as_ptr());
        LLVMAddIncoming(
            result,
            [LLVMConstNull(ty), view].as_mut_ptr(),
            [from, update].as_mut_ptr(),
            2,
        );
        result
    }

    unsafe fn scalar_index(
        &self,
        source: LLVMValueRef,
        index: LLVMValueRef,
        valid: LLVMValueRef,
        repr: Representation,
    ) -> LLVMValueRef {
        let from = LLVMGetInsertBlock(self.builder);
        let parent = Callee {
            function: LLVMGetBasicBlockParent(from),
            signature: null_mut(),
        };
        let start = self.block(parent, c"scalar.index");
        let done = self.block(parent, c"scalar.index.done");
        let [data, len, kind, auxiliary] = self.string_fields(source);
        let word = self.int(32);
        let int = self.int(64);
        let helper = self.define(
            c"pyr_native_string_codepoint",
            word,
            &mut [self.ptr(), int, int, int, int],
            false,
            false,
        );
        self.string_read_only(helper);
        self.branch(valid, start, done);
        self.at(start);
        let mut values = vec![self.c_int(32, 0)];
        let mut blocks = vec![from];
        if repr == Representation::Carrier {
            let byte = self.block(parent, c"scalar.index.byte");
            let fallback = self.block(parent, c"scalar.index.other");
            let tag = LLVMBuildAnd(self.builder, kind, self.c_int(64, !8), c"".as_ptr());
            self.branch(
                self.icmp(Int::LLVMIntEQ, tag, self.c_int(64, 1)),
                byte,
                fallback,
            );
            self.at(byte);
            let ptr = LLVMBuildGEP2(
                self.builder,
                self.int(8),
                data,
                &mut [index][0],
                1,
                c"".as_ptr(),
            );
            let scalar = LLVMBuildLoad2(self.builder, self.int(8), ptr, c"".as_ptr());
            values.push(LLVMBuildZExt(self.builder, scalar, word, c"".as_ptr()));
            blocks.push(byte);
            self.go(done);
            self.at(fallback);
        }
        values.push(self.call(helper, &mut [data, len, kind, auxiliary, index]));
        blocks.push(LLVMGetInsertBlock(self.builder));
        self.go(done);
        self.at(done);
        let result = LLVMBuildPhi(self.builder, word, c"indexed.codepoint".as_ptr());
        LLVMAddIncoming(
            result,
            values.as_mut_ptr(),
            blocks.as_mut_ptr(),
            values.len() as u32,
        );
        result
    }
}

impl FunctionEmitter<'_> {
    pub(super) fn string_repr(&self, id: crate::mir::ValueId) -> Representation {
        self.function.strings.values[id.0]
    }

    pub(super) unsafe fn string_field_address(&self, base: ValueId, field: usize) -> LLVMValueRef {
        let Ty::Record(class) = self.function.values[base.0] else { unreachable!() };
        self.llvm.record_field_address(class, self.values[base.0], field)
    }

    pub(super) unsafe fn acquire_string_field(
        &self, view: LLVMValueRef, storage: bool, program_static: LLVMValueRef,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        let word = llvm.int(32);
        llvm.store(&Ty::Str, self.string_field_input, view);
        llvm.store(&Ty::Str, self.string_out, LLVMConstNull(llvm.value_type(&Ty::Str)));
        let acquire = llvm.define(
            if storage { c"pyr_native_ref_acquire_storage" } else { c"pyr_native_ref_acquire" },
            word, &mut [llvm.ptr(), llvm.ptr(), word], false, false,
        );
        let static_view = LLVMBuildZExt(llvm.builder, program_static, word, c"field.static".as_ptr());
        llvm.call(acquire, &mut [self.string_out, self.string_field_input, static_view])
    }

    pub(super) unsafe fn borrow_string_field_key(&self, view: LLVMValueRef) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let owner = llvm.extract(view, STRING_OWNER);
        let origin = LLVMGetInsertBlock(llvm.builder);
        let dynamic = llvm.block(self.target, c"field.key.dynamic");
        let shared = llvm.block(self.target, c"field.key.shared");
        let copy = llvm.block(self.target, c"field.key.copy");
        let done = llvm.block(self.target, c"field.key.ready");
        let zero = llvm.c_int(32, 0);
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, owner, LLVMConstNull(llvm.ptr())), done, dynamic);
        llvm.at(dynamic);
        // These are the tagged roots used by string_owner.h. Keep the
        // original checked read for a root that cannot grant another owner.
        let bits = LLVMBuildPtrToInt(llvm.builder, owner, llvm.int(64), c"".as_ptr());
        let tag = LLVMBuildAnd(llvm.builder, bits, llvm.c_int(64, 1), c"".as_ptr());
        llvm.branch(llvm.icmp(Int::LLVMIntNE, tag, llvm.c_int(64, 0)), shared, copy);
        llvm.at(shared);
        let base = LLVMBuildAnd(llvm.builder, bits, llvm.c_int(64, -2), c"".as_ptr());
        let root = LLVMBuildIntToPtr(llvm.builder, base, llvm.ptr(), c"".as_ptr());
        let count = llvm.load(&Ty::Int, root);
        let borrowed = LLVMBuildInsertValue(llvm.builder, view, LLVMConstNull(llvm.ptr()), STRING_OWNER as u32,
            c"borrowed.field.key".as_ptr());
        llvm.branch(llvm.icmp(Int::LLVMIntNE, count, llvm.c_int(64, -1)), done, copy);
        llvm.at(copy);
        let status = self.acquire_string_field(view, false, llvm.c_int(1, 0));
        let owned = llvm.load(&Ty::Str, self.string_out);
        llvm.go(done);
        llvm.at(done);
        (llvm.phi(llvm.value_type(&Ty::Str), vec![view, borrowed, owned], vec![origin, shared, copy]),
         llvm.phi(llvm.int(32), vec![zero, zero, status], vec![origin, shared, copy]))
    }

    pub(super) unsafe fn write_string_field(&self, block: BlockId, base: ValueId, field: usize, incoming: ValueId) -> LLVMValueRef {
        let llvm = self.llvm;
        let slot = self.string_field_address(base, field);
        let initial = self.values[incoming.0];
        let replace = |next| {
            let previous = llvm.load(&Ty::Str, slot);
            llvm.store(&Ty::Str, slot, next);
            llvm.drop_string_owner_if_present(llvm.extract(previous, STRING_OWNER));
        };
        let zero = llvm.c_int(32, 0);
        if let Some(&site) = self.function.memory.moved_string_field_writes.get(&block) {
            replace(initial);
            LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), self.owners[&OwnerSlot::Returned(site)]);
            return zero;
        }
        if self.static_list_inputs.contains(&incoming) {
            replace(initial);
            return zero;
        }
        let status = self.acquire_string_field(initial, true, llvm.c_int(1, 0));
        let write = llvm.block(self.target, c"string.field.replace");
        let done = llvm.block(self.target, c"string.field.done");
        llvm.checked_branch(llvm.icmp(Int::LLVMIntEQ, status, zero), write, done);
        llvm.at(write);
        replace(llvm.load(&Ty::Str, self.string_out));
        llvm.go(done);
        llvm.at(done);
        status
    }

    pub(super) unsafe fn checked_string_record(
        &self, place: crate::mir::PlaceId, args: &[ValueId], proof: &InfallibleFieldInitialization,
        total: i64,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let record = &self.plan.records()[self.function.records[place.0]];
        let failed = llvm.block(self.target, c"string.record.failed");
        let mut unwind = failed;
        let zero = llvm.c_int(32, 0);
        let mut prepared = BTreeMap::new();
        for (field, _) in &record.initializers {
            let Some(&param) = proof.prepared_strings.get(field) else { continue };
            let incoming = args[param];
            let initial = self.values[incoming.0];
            let ty = &record.fields[*field].1;
            let input_ty = &self.function.values[incoming.0];
            if *input_ty == Ty::None {
                prepared.insert(*field, LLVMConstNull(llvm.value_type(ty)));
                continue;
            }
            let wrap = |data| {
                if ty.optional_payload() == Some(input_ty) { llvm.pack_optional(ty, data) } else { data }
            };
            if self.static_list_inputs.contains(&incoming) || proof.moved_strings.contains_key(field) {
                prepared.insert(*field, wrap(initial));
                continue;
            }
            let (view, status) = if input_ty.optional_payload().is_some() {
                self.clone_optional(ty, initial, true)
            } else {
                let status = self.acquire_string_field(initial, true, llvm.c_int(1, 0));
                (wrap(llvm.load(&Ty::Str, self.string_out)), status)
            };
            let ready = llvm.block(self.target, c"string.field.prepared");
            llvm.checked_branch(llvm.icmp(Int::LLVMIntEQ, status, zero), ready, unwind);
            llvm.at(ready);
            prepared.insert(*field, view);
            let drop = llvm.block(self.target, c"string.field.unwind");
            llvm.at(drop);
            let token = if ty.optional_payload().is_some() { llvm.optional_owner(ty, view) }
                else { llvm.extract(view, STRING_OWNER) };
            llvm.drop_string_owner_if_present(token);
            llvm.go(unwind);
            unwind = drop;
            llvm.at(ready);
        }
        let null = LLVMConstNull(llvm.ptr());
        let done = llvm.block(self.target, c"string.record.done");
        let parent = if self.function.memory.stack_string_parent == Some(place) {
            self.places[place.0]
        } else {
            let base = llvm.call(self.heap.unwrap().allocate, &mut [llvm.c_int(64, total)]);
            let init = llvm.block(self.target, c"string.record.init");
            llvm.checked_branch(llvm.icmp(Int::LLVMIntNE, base, null), init, unwind);
            llvm.at(init);
            LLVMBuildStore(llvm.builder, llvm.c_int(64, 1), base);
            llvm.byte_offset(base, 8)
        };
        self.initialize_record(place, args, parent, Some(proof), &prepared);
        let ready = LLVMGetInsertBlock(llvm.builder);
        llvm.go(done);
        llvm.at(failed);
        llvm.go(done);
        llvm.at(done);
        let result = LLVMBuildPhi(llvm.builder, llvm.ptr(), c"string.record".as_ptr());
        let status = LLVMBuildPhi(llvm.builder, llvm.int(32), c"string.record.status".as_ptr());
        LLVMAddIncoming(result, [parent, null].as_mut_ptr(), [ready, failed].as_mut_ptr(), 2);
        LLVMAddIncoming(status, [zero, llvm.c_int(32, Fault::Memory as i64)].as_mut_ptr(),
            [ready, failed].as_mut_ptr(), 2);
        (result, status)
    }

    pub(super) unsafe fn release_stack_string_parent(&self, place: crate::mir::PlaceId, parent: LLVMValueRef) {
        let llvm = self.llvm;
        let class = self.function.records[place.0];
        let record = &self.plan.records()[class];
        let drop = llvm.block(self.target, c"stack.record.fields");
        let done = llvm.block(self.target, c"stack.record.done");
        llvm.branch(llvm.icmp(Int::LLVMIntNE, parent, LLVMConstNull(llvm.ptr())), drop, done);
        llvm.at(drop);
        for (field, _) in record.initializers.iter().rev() {
            if record.fields[*field].1 == Ty::Str {
                let addr = llvm.record_field_address(class, parent, *field);
                let token = llvm.extract(llvm.load(&Ty::Str, addr), STRING_OWNER);
                llvm.drop_string_owner_if_present(token);
            }
        }
        llvm.go(done);
        llvm.at(done);
    }

    unsafe fn string_window(
        &self,
        source: LLVMValueRef,
        repr: Representation,
        start: LLVMValueRef,
        len: LLVMValueRef,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        let [base, input_len, kind, auxiliary] = llvm.string_fields(source);
        let zero = llvm.c_int(64, 0);
        let nonempty = llvm.icmp(Int::LLVMIntNE, len, zero);
        let start = llvm.choose(nonempty, start, zero);
        let (data, extra) = if repr.fixed() {
            let width = llvm.c_int(64, repr.kind().unwrap() & 7);
            let mut offset = LLVMBuildMul(llvm.builder, start, width, c"".as_ptr());
            let address = LLVMBuildGEP2(
                llvm.builder,
                llvm.int(8),
                base,
                &mut offset,
                1,
                c"".as_ptr(),
            );
            (
                address,
                LLVMBuildMul(llvm.builder, len, width, c"".as_ptr()),
            )
        } else if repr == Representation::Utf8 {
            llvm.utf8_window(base, input_len, auxiliary, start, len)
        } else if repr == Representation::Indexed {
            (
                base,
                LLVMBuildAdd(llvm.builder, auxiliary, start, c"".as_ptr()),
            )
        } else {
            let int = llvm.int(64);
            let window = llvm.define(
                c"pyr_native_string_window",
                LLVMVoidTypeInContext(llvm.context),
                &mut [llvm.ptr(), llvm.ptr(), int, int, int, int, int],
                false,
                false,
            );
            llvm.call(
                window,
                &mut [
                    self.string_out,
                    base,
                    input_len,
                    kind,
                    auxiliary,
                    start,
                    len,
                ],
            );
            let result = llvm.load(&Ty::Str, self.string_out);
            (llvm.extract(result, 0), llvm.extract(result, 3))
        };
        let data = llvm.choose(nonempty, data, llvm.empty_string_data());
        let extra = llvm.choose(nonempty, extra, zero);
        let owner = llvm.choose(
            nonempty,
            llvm.extract(source, STRING_OWNER),
            LLVMConstNull(llvm.ptr()),
        );
        llvm.pack(llvm.value_type(&Ty::Str), &[data, len, kind, extra, owner])
    }

    unsafe fn selected_window(
        &self,
        block: BlockId,
        source: crate::mir::ValueId,
        start: LLVMValueRef,
        count: LLVMValueRef,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let value = self.values[source.0];
        if !self.function.memory.detached_strings.contains(&block) {
            if let Some(offsets) = self.function.strings.literal_window_offsets.get(&block) {
                let encoded: Vec<_> = offsets.iter().flat_map(|offset| offset.to_le_bytes()).collect();
                let table = llvm.immutable_bytes_global(c"string.window.offsets", &encoded, 2);
                let offset_at = |mut index| {
                    let slot = LLVMBuildGEP2(llvm.builder, llvm.int(16), table,
                        &mut index, 1, c"window.offset.slot".as_ptr());
                    let offset = LLVMBuildLoad2(llvm.builder, llvm.int(16), slot, c"window.offset".as_ptr());
                    LLVMBuildZExt(llvm.builder, offset, llvm.int(64), c"".as_ptr())
                };
                let mut first = offset_at(start);
                let last = offset_at(LLVMBuildAdd(llvm.builder, start, count, c"".as_ptr()));
                let bytes = LLVMBuildSub(llvm.builder, last, first, c"".as_ptr());
                let [data, _, kind, _] = llvm.string_fields(value);
                let data = LLVMBuildGEP2(llvm.builder, llvm.int(8), data, &mut first, 1, c"".as_ptr());
                let view = llvm.pack(llvm.value_type(&Ty::Str), &[
                    data, count, kind, bytes, LLVMConstNull(llvm.ptr()),
                ]);
                return (view, llvm.c_int(32, 0));
            }
            if let Some(offsets) = self.function.strings.suffix_offsets.get(&block) {
                let encoded: Vec<_> = offsets
                    .iter()
                    .flat_map(|offset| offset.to_le_bytes())
                    .collect();
                let table = llvm.immutable_bytes_global(c"string.suffix.offsets", &encoded, 2);
                let entry = LLVMBuildGEP2(
                    llvm.builder,
                    llvm.int(16),
                    table,
                    &mut [start][0],
                    1,
                    c"".as_ptr(),
                );
                let offset = LLVMBuildLoad2(llvm.builder, llvm.int(16), entry, c"".as_ptr());
                let mut offset = LLVMBuildZExt(llvm.builder, offset, llvm.int(64), c"".as_ptr());
                let [data, _, kind, bytes] = llvm.string_fields(value);
                let pointer = LLVMBuildGEP2(
                    llvm.builder,
                    llvm.int(8),
                    data,
                    &mut offset,
                    1,
                    c"".as_ptr(),
                );
                let remaining = LLVMBuildSub(llvm.builder, bytes, offset, c"".as_ptr());
                let view = llvm.pack(
                    llvm.value_type(&Ty::Str),
                    &[pointer, count, kind, remaining, LLVMConstNull(llvm.ptr())],
                );
                return (view, llvm.c_int(32, 0));
            }
            return (
                self.string_window(value, self.string_repr(source), start, count),
                llvm.c_int(32, 0),
            );
        }
        let [data, length, kind, auxiliary] = llvm.string_fields(value);
        let int = llvm.int(64);
        let copy = llvm.define(
            c"pyr_native_string_copy_window",
            llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), int, int, int, int, int],
            false,
            false,
        );
        let status = llvm.call(
            copy,
            &mut [self.string_out, data, length, kind, auxiliary, start, count],
        );
        (llvm.load(&Ty::Str, self.string_out), status)
    }

    pub(super) unsafe fn checked_string(
        &self,
        block: BlockId,
        op: &Fallible,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let ptr = llvm.ptr();
        let int = llvm.int(64);
        let status = llvm.int(32);
        let out = self.string_out;
        let value = |id: crate::mir::ValueId| self.values[id.0];
        let call = |name, types: &mut [LLVMTypeRef], args: &mut [LLVMValueRef]| {
            llvm.call(llvm.define(name, status, types, false, false), args)
        };
        match op {
            Fallible::StringConcat(a, b) => {
                let [ap, al, ak, ax] = llvm.string_fields(value(*a));
                let [bp, bl, bk, bx] = llvm.string_fields(value(*b));
                let (left, right) = (self.string_repr(*a), self.string_repr(*b));
                let indexed = self.function.strings.build_index.contains(&block);
                if self.function.memory.length_only_field_concats.contains(&block) {
                    let quick = llvm.block(self.target, c"concat.length");
                    let fallback = llvm.block(self.target, c"concat.length.fallback");
                    let done = llvm.block(self.target, c"concat.length.ready");
                    // Stay below the allocation bound for every encoding and
                    // index policy. Large values use the original checked path.
                    let limit = llvm.c_int(64, (i64::MAX - 128) / 32);
                    let small = LLVMBuildAnd(llvm.builder, llvm.icmp(Int::LLVMIntULE, al, limit),
                        llvm.icmp(Int::LLVMIntULE, bl, limit), c"".as_ptr());
                    llvm.branch(small, quick, fallback);
                    llvm.at(quick);
                    let points = LLVMBuildAdd(llvm.builder, al, bl, c"concat.points".as_ptr());
                    let null = LLVMConstNull(ptr);
                    let empty = llvm.c_int(64, 0);
                    let ty = llvm.value_type(&Ty::Str);
                    let length_only = llvm.pack(ty, &[null, points, empty, empty, null]);
                    llvm.go(done);
                    llvm.at(fallback);
                    let code = call(c"pyr_native_string_concat_shared",
                        &mut [ptr, ptr, int, int, int, ptr, int, int, int, status],
                        &mut [out, ap, al, ak, ax, bp, bl, bk, bx, llvm.c_int(32, if indexed { 2 } else { 0 })]);
                    let owned = llvm.load(&Ty::Str, out);
                    llvm.go(done);
                    llvm.at(done);
                    return (llvm.phi(ty, vec![length_only, owned], vec![quick, fallback]),
                        llvm.phi(status, vec![llvm.c_int(32, 0), code], vec![quick, fallback]));
                }
                let direct =
                    (left.utf8_bytes() && right.utf8_bytes()) || (left.fixed() && left == right);
                let shared = self.function.memory.shared_element_concats.contains(&block)
                    && !self.function.strings.concat_windows.contains_key(&block);
                let small = self.function.strings.small_concats.get(&block)
                    .or_else(|| self.reference_list_layouts.small_concats.get(&block));
                if shared && (indexed || !direct || small.is_none()) {
                    let code = call(
                        c"pyr_native_string_concat_shared",
                        &mut [ptr, ptr, int, int, int, ptr, int, int, int, status],
                        &mut [out, ap, al, ak, ax, bp, bl, bk, bx,
                            llvm.c_int(32, if indexed { 2 } else { 0 })],
                    );
                    return (llvm.load(&Ty::Str, out), code);
                }
                if let Some(&(ab, bb, points)) = small {
                    let bytes = llvm.c_int(64, (ab + bb) as i64);
                    let kind = if left == right {
                        left.kind().unwrap()
                    } else {
                        16
                    };
                    let copy_bytes = |data| {
                        if ab > 0 {
                            LLVMBuildMemCpy(
                                llvm.builder,
                                data,
                                1,
                                ap,
                                1,
                                llvm.c_int(64, ab as i64),
                            );
                        }
                        if bb > 0 {
                            LLVMBuildMemCpy(
                                llvm.builder,
                                llvm.byte_offset(data, ab as i64),
                                1,
                                bp,
                                1,
                                llvm.c_int(64, bb as i64),
                            );
                        }
                    };
                    let pack = |data, owner| {
                        llvm.pack(
                            llvm.value_type(&Ty::Str),
                            &[
                                data,
                                llvm.c_int(64, points as i64),
                                llvm.c_int(64, kind),
                                bytes,
                                owner,
                            ],
                        )
                    };
                    if !shared && let Some(&slot) = self.stack_concats.get(&block) {
                        copy_bytes(slot);
                        return (pack(slot, LLVMConstNull(ptr)), llvm.c_int(32, 0));
                    }
                    let malloc = llvm.define(c"malloc", ptr, &mut [int], false, false);
                    let header = if shared {
                        LLVMABISizeOfType(llvm.data, int)
                            + LLVMABISizeOfType(llvm.data, llvm.value_type(&Ty::Str))
                    } else { 0 };
                    let root = llvm.call(malloc, &mut [llvm.c_int(64, (header as usize + ab + bb) as i64)]);
                    let failed = llvm.icmp(Int::LLVMIntEQ, root, LLVMConstNull(ptr));
                    let copy = llvm.block(self.target, c"concat.copy");
                    let done = llvm.block(self.target, c"concat.done");
                    let origin = LLVMGetInsertBlock(llvm.builder);
                    llvm.branch(failed, done, copy);
                    llvm.at(copy);
                    let shared_view = if shared {
                        let data = llvm.byte_offset(root, header as i64);
                        let bits = LLVMBuildPtrToInt(llvm.builder, root, int, c"shared.bits".as_ptr());
                        let tagged = LLVMBuildOr(llvm.builder, bits, llvm.c_int(64, 1), c"".as_ptr());
                        let owner = LLVMBuildIntToPtr(llvm.builder, tagged, ptr, c"shared.owner".as_ptr());
                        let view = pack(data, owner);
                        llvm.store(&Ty::Int, root, llvm.c_int(64, 1));
                        LLVMBuildStore(llvm.builder, view, llvm.byte_offset(root, 8));
                        copy_bytes(data);
                        Some(view)
                    } else {
                        copy_bytes(root);
                        None
                    };
                    llvm.go(done);
                    llvm.at(done);
                    let result = if let Some(view) = shared_view {
                        let ty = LLVMTypeOf(view);
                        llvm.phi(ty, vec![LLVMConstNull(ty), view], vec![origin, copy])
                    } else {
                        pack(root, root)
                    };
                    let code = llvm.choose(failed, llvm.status(Fault::Memory), llvm.c_int(32, 0));
                    return (result, code);
                }
                let code = if let Some(window) = self.function.strings.concat_windows.get(&block) {
                    if left == Representation::Utf8
                        && !matches!(right, Representation::Indexed | Representation::Carrier)
                    {
                        let bounds = (window.lower << 32) | window.upper;
                        call(
                            c"pyr_native_utf8_concat_window",
                            &mut [ptr, ptr, int, int, ptr, int, int, int, int],
                            &mut [out, ap, al, ax, bp, bl, bk, bx, llvm.c_int(64, bounds)],
                        )
                    } else {
                        call(
                            c"pyr_native_string_concat_window",
                            &mut [ptr, ptr, int, int, int, ptr, int, int, int, int, int],
                            &mut [
                                out,
                                ap,
                                al,
                                ak,
                                ax,
                                bp,
                                bl,
                                bk,
                                bx,
                                llvm.c_int(64, window.lower),
                                llvm.c_int(64, window.upper),
                            ],
                        )
                    }
                } else if !indexed && direct {
                    let kind = if left == right {
                        left.kind().unwrap()
                    } else {
                        16
                    };
                    call(
                        c"pyr_native_string_concat_direct",
                        &mut [ptr, ptr, int, int, ptr, int, int, int],
                        &mut [out, ap, al, ax, bp, bl, bx, llvm.c_int(64, kind)],
                    )
                } else {
                    call(
                        c"pyr_native_string_concat",
                        &mut [ptr, ptr, int, int, int, ptr, int, int, int, status],
                        &mut [
                            out,
                            ap,
                            al,
                            ak,
                            ax,
                            bp,
                            bl,
                            bk,
                            bx,
                            llvm.c_int(32, if indexed { 2 } else { 0 }),
                        ],
                    )
                };
                (llvm.load(&Ty::Str, out), code)
            }
            Fallible::StringIndex(id, index) => {
                let source = value(*id);
                let length = llvm.extract(source, 1);
                let idx = llvm.normalize_signed_index(value(*index), length);
                let valid = llvm.icmp(Int::LLVMIntULT, idx, length);
                if self.function.strings.scalar_indexes.contains(&block) {
                    return (
                        llvm.scalar_index(source, idx, valid, self.string_repr(*id)),
                        llvm.choose(
                            valid,
                            llvm.c_int(32, 0),
                            llvm.c_int(32, Fault::Index as i64),
                        ),
                    );
                }
                if let Some(&cursor) = self.string_cursors.get(&block) {
                    return (
                        llvm.utf8_cursor_view(source, idx, valid, cursor),
                        llvm.choose(
                            valid,
                            llvm.c_int(32, 0),
                            llvm.c_int(32, Fault::Index as i64),
                        ),
                    );
                }
                let input = value(*index);
                if self.string_repr(*id) == Representation::Utf8
                    && !self.function.memory.detached_strings.contains(&block)
                    && !LLVMIsAConstantInt(input).is_null()
                    && LLVMConstIntGetSExtValue(input) == -1
                {
                    return (
                        llvm.utf8_last_view(source, valid),
                        llvm.choose(
                            valid,
                            llvm.c_int(32, 0),
                            llvm.c_int(32, Fault::Index as i64),
                        ),
                    );
                }
                let count = LLVMBuildZExt(llvm.builder, valid, int, c"".as_ptr());
                let start = llvm.choose(valid, idx, llvm.c_int(64, 0));
                let (result, status) = self.selected_window(block, *id, start, count);
                (
                    result,
                    llvm.choose(valid, status, llvm.c_int(32, Fault::Index as i64)),
                )
            }
            Fallible::StringSlice(id, ..)
                if self.function.strings.forwarded_windows.contains(&block) =>
            {
                (value(*id), llvm.c_int(32, 0))
            }
            Fallible::StringSlice(id, lower, upper, step) => {
                let source = value(*id);
                let zero = llvm.c_int(64, 0);
                if *step == 0 {
                    (
                        LLVMConstNull(llvm.value_type(&Ty::Str)),
                        llvm.c_int(32, Fault::Value as i64),
                    )
                } else {
                    let length = llvm.extract(source, 1);
                    let start = llvm.clamp_slice_bound(value(*lower), length);
                    let end = llvm.clamp_slice_bound(value(*upper), length);
                    let size = LLVMBuildSub(llvm.builder, end, start, c"".as_ptr());
                    let len = llvm.choose(llvm.icmp(Int::LLVMIntUGT, end, start), size, zero);
                    self.selected_window(block, *id, start, len)
                }
            }
            Fallible::Print(source) => {
                let [data, length, kind, auxiliary] = llvm.string_fields(value(*source));
                let result = if self.string_repr(*source).utf8_bytes() {
                    call(
                        c"pyr_native_utf8_print",
                        &mut [ptr, int],
                        &mut [data, auxiliary],
                    )
                } else {
                    call(
                        c"pyr_native_string_print",
                        &mut [ptr, int, int, int],
                        &mut [data, length, kind, auxiliary],
                    )
                };
                (llvm.c_int(8, 0), result)
            }
            _ => unreachable!("verified checked string operation"),
        }
    }
}

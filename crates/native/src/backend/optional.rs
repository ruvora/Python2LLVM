//! Optional values use a native presence byte or an existing nullable reference.
use super::*;

impl Module {
    pub(super) unsafe fn pack_optional(&self, ty: &Ty, payload: LLVMValueRef) -> LLVMValueRef {
        if ty.optional_payload().unwrap().identity_reference() {
            payload
        } else {
            self.pack(self.value_type(ty), &[self.c_int(8, 1), payload])
        }
    }

    pub(super) unsafe fn optional_present(&self, ty: &Ty, value: LLVMValueRef) -> LLVMValueRef {
        if ty.optional_payload().unwrap().identity_reference() {
            self.icmp(Int::LLVMIntNE, value, LLVMConstNull(self.ptr()))
        } else {
            self.icmp(Int::LLVMIntNE, self.extract(value, 0), self.c_int(8, 0))
        }
    }

    pub(super) unsafe fn optional_data(&self, ty: &Ty, value: LLVMValueRef) -> LLVMValueRef {
        if ty.optional_payload().unwrap().identity_reference() { value } else { self.extract(value, 1) }
    }

    pub(super) unsafe fn optional_owner(&self, ty: &Ty, value: LLVMValueRef) -> LLVMValueRef {
        if ty.optional_payload() == Some(&Ty::Str) {
            self.extract(self.optional_data(ty, value), strings::STRING_OWNER)
        } else {
            value
        }
    }

    pub(super) unsafe fn release_optional_owner(&self, ty: &Ty, owner: LLVMValueRef,
        record_releases: &BTreeMap<usize, Callee>, leaf: Option<Callee>)
    {
        let payload = ty.optional_payload().unwrap();
        if *payload == Ty::Str {
            self.drop_string_owner_if_present(owner);
        } else if let Ty::Record(class) = payload {
            let release = record_releases.get(class).copied().or(leaf).expect("verified shared optional record");
            self.call(release, &mut [owner]);
        } else {
            self.release_container_field(payload.container_field_layout().unwrap(), owner, record_releases);
        }
    }
}

impl FunctionEmitter<'_> {
    pub(super) unsafe fn retain_nullable(&self, payload: &Ty, pointer: LLVMValueRef) {
        let llvm = self.llvm;
        if matches!(payload, Ty::Record(_)) {
            let present = llvm.block(self.target, c"optional.retain");
            let done = llvm.block(self.target, c"optional.retained");
            llvm.branch(llvm.icmp(Int::LLVMIntNE, pointer, LLVMConstNull(llvm.ptr())), present, done);
            llvm.at(present);
            llvm.call(self.heap.unwrap().shared.unwrap().0, &mut [pointer]);
            llvm.go(done);
            llvm.at(done);
        } else {
            llvm.retain_container_field(payload.container_field_layout().unwrap(), pointer);
        }
    }

    unsafe fn copy_optional_payload(&self, payload: &Ty, value: LLVMValueRef, storage: bool,
        static_string: LLVMValueRef) -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        if *payload == Ty::Str {
            let status = self.acquire_string_field(value, storage, static_string);
            (llvm.load(&Ty::Str, self.string_out), status)
        } else {
            self.retain_nullable(payload, value);
            (value, llvm.c_int(32, 0))
        }
    }

    pub(super) unsafe fn clone_optional(&self, ty: &Ty, value: LLVMValueRef, storage: bool)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let payload = ty.optional_payload().unwrap();
        if payload.identity_reference() {
            self.retain_nullable(payload, value);
            return (value, llvm.c_int(32, 0));
        }
        // Managed optional string carriers are canonical. An active carrier
        // with a null token points to program-lifetime storage.
        let absent = LLVMGetInsertBlock(llvm.builder);
        let some = llvm.block(self.target, c"optional.copy.value");
        let done = llvm.block(self.target, c"optional.copy.done");
        llvm.branch(llvm.optional_present(ty, value), some, done);
        llvm.at(some);
        let data = llvm.optional_data(ty, value);
        let token = llvm.extract(data, strings::STRING_OWNER);
        let static_string = llvm.icmp(Int::LLVMIntEQ, token, LLVMConstNull(llvm.ptr()));
        let (data, status) = self.copy_optional_payload(payload, data, storage, static_string);
        let packed = llvm.pack_optional(ty, data);
        let acquired = LLVMGetInsertBlock(llvm.builder);
        llvm.go(done);
        llvm.at(done);
        let layout = llvm.value_type(ty);
        (llvm.phi(layout, vec![LLVMConstNull(layout), packed], vec![absent, acquired]),
         llvm.phi(llvm.int(32), vec![llvm.c_int(32, 0), status], vec![absent, acquired]))
    }

    pub(super) unsafe fn checked_optional(&self, block: BlockId, op: &Fallible) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let zero = llvm.c_int(32, 0);
        let ty = |value: ValueId| &self.function.values[value.0];
        let value = |id: ValueId| self.values[id.0];
        let move_from = self.function.memory.moved_optional_records.get(&block).map(|&source| {
            self.owners[&OwnerSlot::Returned(source)]
        });
        let take = |incoming| {
            if let Some(slot) = move_from {
                LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), slot);
                (value(incoming), zero)
            } else {
                self.clone_optional(ty(incoming), value(incoming), matches!(op, Fallible::OptionalFieldWrite(..)))
            }
        };
        match *op {
            Fallible::OptionalValue(input) => {
                let static_string = llvm.c_int(1, i64::from(self.static_list_inputs.contains(&input)));
                let (data, status) = self.copy_optional_payload(ty(input), value(input), false, static_string);
                (llvm.pack_optional(&Ty::Optional(Box::new(ty(input).clone())), data), status)
            }
            Fallible::OptionalClone(input) => take(input),
            Fallible::OptionalGet(input, _) => {
                let payload = ty(input).optional_payload().unwrap();
                let raw = llvm.optional_data(ty(input), value(input));
                if self.function.memory.borrowed_optional_records.contains(&block) {
                    return (raw, zero);
                }
                let static_string = if *payload == Ty::Str {
                    llvm.icmp(Int::LLVMIntEQ, llvm.extract(raw, strings::STRING_OWNER), LLVMConstNull(llvm.ptr()))
                } else {
                    llvm.c_int(1, 0)
                };
                self.copy_optional_payload(payload, raw, false, static_string)
            }
            Fallible::OptionalFieldRead(base, field) => {
                let Ty::Record(class) = *ty(base) else { unreachable!() };
                let field_ty = &self.plan.records()[class].fields[field].1;
                let slot = llvm.record_field_address(class, value(base), field);
                let current = llvm.load(field_ty, slot);
                if self.function.memory.moved_optional_field_reads.contains(&block) {
                    llvm.store(field_ty, slot, LLVMConstNull(llvm.value_type(field_ty)));
                    (current, zero)
                } else {
                    self.clone_optional(field_ty, current, false)
                }
            }
            Fallible::OptionalFieldWrite(base, field, incoming) => {
                let Ty::Record(class) = *ty(base) else { unreachable!() };
                let field_ty = ty(incoming);
                let slot = llvm.record_field_address(class, value(base), field);
                let (next, status) = take(incoming);
                let publish = llvm.block(self.target, c"optional.publish");
                let done = llvm.block(self.target, c"optional.published");
                llvm.checked_branch(llvm.icmp(Int::LLVMIntEQ, status, llvm.c_int(32, 0)), publish, done);
                llvm.at(publish);
                let old = llvm.load(field_ty, slot);
                llvm.store(field_ty, slot, next);
                llvm.release_optional_owner(field_ty, llvm.optional_owner(field_ty, old),
                    self.record_field_releases, self.heap.and_then(|heap| heap.shared.map(|(_, release)| release)));
                llvm.go(done);
                llvm.at(done);
                (llvm.c_int(8, 0), status)
            }
            _ => unreachable!("verified optional operation"),
        }
    }
}

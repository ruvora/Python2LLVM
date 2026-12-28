//! Typed list access and the checked boundary to dynamic buffer management.
use super::*;

const REF_LIST_LITERAL_STACK_LIMIT: usize = 64;

impl Module {
    pub(super) unsafe fn list_layout(&self) -> LLVMTypeRef {
        self.aggregate(&mut [self.ptr(), self.int(64), self.int(64)])
    }

    pub(super) unsafe fn list_field(&self, list: LLVMValueRef, field: u32) -> LLVMValueRef {
        LLVMBuildStructGEP2(self.builder, self.list_layout(), list, field, c"".as_ptr())
    }

    unsafe fn list_load(&self, ty: &Ty, place: LLVMValueRef) -> LLVMValueRef {
        if *ty != Ty::Bool {
            return self.load(ty, place);
        }
        let byte = LLVMBuildLoad2(self.builder, self.int(8), place, c"bool.element".as_ptr());
        // The exact Bool type and initialization contract restrict every stored byte to 0 or 1.
        let mut bounds = [
            LLVMValueAsMetadata(self.c_int(8, 0)),
            LLVMValueAsMetadata(self.c_int(8, 2)),
        ];
        let range = LLVMMDNodeInContext2(self.context, bounds.as_mut_ptr(), 2);
        let kind = LLVMGetMDKindIDInContext(self.context, c"range".as_ptr(), 5);
        LLVMSetMetadata(byte, kind, LLVMMetadataAsValue(self.context, range));
        LLVMBuildTrunc(self.builder, byte, self.int(1), c"".as_ptr())
    }

    pub(super) unsafe fn guarded_list_load(
        &self,
        ty: &Ty,
        list: LLVMValueRef,
        index: LLVMValueRef,
    ) -> LLVMValueRef {
        self.list_load(ty, self.list_element(ty, list, index))
    }

    pub(super) unsafe fn list_len(&self, list: LLVMValueRef) -> LLVMValueRef {
        self.load(&Ty::Int, self.list_field(list, 1))
    }

    pub(super) unsafe fn list_element(
        &self,
        ty: &Ty,
        list: LLVMValueRef,
        mut index: LLVMValueRef,
    ) -> LLVMValueRef {
        let base = LLVMBuildLoad2(
            self.builder,
            self.ptr(),
            self.list_field(list, 0),
            c"data".as_ptr(),
        );
        LLVMBuildGEP2(
            self.builder,
            self.memory_type(ty),
            base,
            &mut index,
            1,
            c"".as_ptr(),
        )
    }

    pub(super) unsafe fn list_ownership(&self, name: &CStr, pointer: LLVMValueRef) {
        let drop = self.define(
            name,
            LLVMVoidTypeInContext(self.context),
            &mut [self.ptr()],
            false,
            false,
        );
        self.call(drop, &mut [pointer]);
    }
}

impl FunctionEmitter<'_> {
    unsafe fn prepare_record_slot(&self, block: BlockId, element: ListElement, index: usize, value: LLVMValueRef) {
        let llvm = self.llvm;
        if element.nested() {
            // Active nested slots use the same proven shared header as records.
            // The slot's exact non-null descriptor needs only the inline retain.
            llvm.call(self.heap.unwrap().shared.unwrap().0, &mut [value]);
            return;
        }
        match self.function.memory.record_list_mode(&Ty::List(element)) {
            Some(RecordListMode::Shared) => {
                if let Some(&place) = self.function.memory.shared_record_list_moves.get(&block) {
                    let owner = self.owners[&OwnerSlot::Constructor(place)];
                    LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), owner);
                } else {
                    let retain = self.heap.unwrap().shared.unwrap().0;
                    llvm.call(retain, &mut [value]);
                }
            }
            Some(RecordListMode::Owned) => {
                let owner = self.owners[&self.function.memory.record_slot_moves[&block][index]];
                LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), owner);
            }
            _ => {}
        }
    }

    unsafe fn replace_record_slot(&self, block: BlockId, element: ListElement, place: LLVMValueRef, value: LLVMValueRef) {
        let llvm = self.llvm;
        let ty = element.ty();
        let mode = if element.nested() { Some(RecordListMode::Shared) }
            else { self.function.memory.record_list_mode(&Ty::List(element)) };
        match mode {
            Some(RecordListMode::Shared) => {
                let previous = llvm.list_load(&ty, place);
                let write = llvm.block(self.target, c"record.list.replace");
                let done = llvm.block(self.target, c"record.list.replaced");
                if self.function.memory.shared_record_list_moves.contains_key(&block) {
                    llvm.go(write);
                } else {
                    llvm.branch(llvm.icmp(Int::LLVMIntEQ, previous, value), done, write);
                }
                llvm.at(write);
                self.prepare_record_slot(block, element, 0, value);
                llvm.store(&ty, place, value);
                let release = if element.nested() {
                    llvm.descriptor_release(&ty, self.record_field_releases)
                } else if let ListElement::Record(class) = element
                    && let Some(&release) = self.record_field_releases.get(&class)
                {
                    release
                } else {
                    self.heap.unwrap().shared.unwrap().1
                };
                llvm.call(release, &mut [previous]);
                llvm.go(done);
                llvm.at(done);
            }
            Some(RecordListMode::Owned) => {
                let previous = llvm.list_load(&ty, place);
                self.prepare_record_slot(block, element, 0, value);
                llvm.store(&ty, place, value);
                llvm.call(self.heap.unwrap().release, &mut [previous]);
            }
            _ => llvm.store(&ty, place, value),
        }
    }

    fn list_slot_type(&self, element: ListElement, layout: RefListLayout) -> Ty {
        if element == ListElement::ByteArray {
            return Ty::ByteSlot;
        }
        if element == ListElement::Str && matches!(layout, RefListLayout::Static | RefListLayout::Whole) {
            // The slot holds an immutable view or a tagged shared root.
            Ty::List(ListElement::Str)
        } else {
            element.ty()
        }
    }

    fn list_stride(&self, element: ListElement, layout: RefListLayout) -> i64 {
        if element == ListElement::Str { layout.stride() } else { element.bytes() }
    }

    unsafe fn list_stored_value(&self, layout: RefListLayout, item: ValueId) -> LLVMValueRef {
        if layout == RefListLayout::Static {
            debug_assert!(self.reference_list_layouts.literal_views.contains(&item));
            if let Some(&slot) = self.static_list_read_slots.get(&item) {
                return LLVMBuildLoad2(self.llvm.builder, self.llvm.ptr(), slot, c"list.static.handle".as_ptr());
            }
            let view = self.values[item.0];
            let data = self.llvm.extract(view, 0);
            let prefix = LLVMABISizeOfType(self.llvm.data, self.llvm.value_type(&Ty::Str));
            self.llvm.byte_offset(data, -(prefix as i64))
        } else {
            self.values[item.0]
        }
    }

    unsafe fn list_read_value(&self, element: ListElement, layout: RefListLayout, item: LLVMValueRef) -> LLVMValueRef {
        if layout == RefListLayout::Static {
            self.llvm.load(&Ty::Str, item)
        } else if layout == RefListLayout::Whole {
            self.whole_view(item)
        } else if element == ListElement::Str {
            LLVMBuildInsertValue(self.llvm.builder, item, LLVMConstNull(self.llvm.ptr()),
                strings::STRING_OWNER as u32, c"list.borrow".as_ptr())
        } else {
            item
        }
    }

    unsafe fn ref_input_type(&self) -> LLVMTypeRef {
        let llvm = self.llvm;
        llvm.aggregate(&mut [llvm.value_type(&Ty::Str), llvm.ptr(), llvm.int(64)])
    }

    fn ref_list_layout(&self, block: BlockId, op: &Fallible) -> Option<RefListLayout> {
        let value = match op {
            Fallible::ListNew(ListElement::Str, _) => {
                let Some(Term::Try { success, .. }) = &self.function.blocks[block.0].end else {
                    unreachable!("verified reference list allocation");
                };
                self.function.blocks[success.0].params[0]
            }
            Fallible::ListRead(list, _)
            | Fallible::ListWrite(list, ..)
            | Fallible::ListAppend(list, _)
            | Fallible::ListPop(list, _)
            | Fallible::ListPopLast(list)
            | Fallible::ListSlice(list, ..) => *list,
            _ => return None,
        };
        (self.function.values[value.0] == Ty::List(ListElement::Str))
            .then(|| self.reference_list_layouts.values[value.0])
    }

    unsafe fn ref_input(&self, inputs: LLVMValueRef, index: usize, value: ValueId, owner: Option<OwnerSlot>) {
        let llvm = self.llvm;
        let ty = self.ref_input_type();
        let place = LLVMBuildGEP2(llvm.builder, ty, inputs,
            &mut llvm.c_int(64, index as i64), 1, c"ref.input".as_ptr());
        let literal = self.reference_list_layouts.literal_views.contains(&value);
        let program_static = literal || self.function.memory.static_list_strings.contains(&value)
            || self.static_list_inputs.contains(&value);
        let flags = i64::from(program_static) | (i64::from(literal) << 1);
        let input = llvm.pack(ty, &[
            self.values[value.0],
            owner.map_or(LLVMConstNull(llvm.ptr()), |slot| self.owners[&slot]),
            llvm.c_int(64, flags),
        ]);
        LLVMBuildStore(llvm.builder, input, place);
    }

    unsafe fn checked_ref_list_create(
        &self,
        block: BlockId,
        items: &[ValueId],
        shared: LLVMValueRef,
        layout: RefListLayout,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let ptr = llvm.ptr();
        let int = llvm.int(64);
        if let Some(&capacity) = self.function.memory.managed_stack_lists.get(&block) {
            let (list, data) = self.stack_lists[&block];
            LLVMBuildStore(llvm.builder, data, llvm.list_field(list, 0));
            llvm.store(&Ty::Int, llvm.list_field(list, 1), llvm.c_int(64, 0));
            llvm.store(&Ty::Int, llvm.list_field(list, 2), llvm.c_int(64, capacity as i64));
            for (index, &item) in items.iter().enumerate() {
                self.ref_input(self.ref_list_inputs, index, item, None);
            }
            let init = llvm.define(c"pyr_native_ref_list_init_layout", llvm.int(32),
                &mut [ptr, ptr, int, int], false, false);
            let status = llvm.call(init, &mut [list, self.ref_list_inputs,
                llvm.c_int(64, items.len() as i64), llvm.c_int(64, layout as i64)]);
            return (list, status);
        }
        let create = llvm.define(c"pyr_native_ref_list_new_layout", llvm.int(32),
            &mut [ptr, ptr, int, int, int], false, false);
        let fill = |inputs| {
            for (index, &item) in items.iter().enumerate() {
                self.ref_input(inputs, index, item, None);
            }
            let count = llvm.c_int(64, items.len() as i64);
            let status = llvm.call(create, &mut [self.list_result, inputs, count, shared,
                llvm.c_int(64, layout as i64)]);
            let result = LLVMBuildLoad2(llvm.builder, ptr, self.list_result, c"ref.list".as_ptr());
            (result, status)
        };
        if items.len() <= REF_LIST_LITERAL_STACK_LIMIT {
            return fill(self.ref_list_inputs);
        }
        // The generated application's scratch size is bounded independently of compiler input size.
        let bytes = u64::try_from(items.len()).unwrap() * LLVMABISizeOfType(llvm.data, self.ref_input_type());
        let malloc = llvm.define(c"malloc", ptr, &mut [int], false, false);
        let inputs = llvm.call(malloc, &mut [llvm.c_int(64, i64::try_from(bytes).unwrap())]);
        let origin = LLVMGetInsertBlock(llvm.builder);
        let initialize = llvm.block(self.target, c"ref.list.initialize");
        let done = llvm.block(self.target, c"ref.list.prepared");
        let null = LLVMConstNull(ptr);
        llvm.branch(llvm.icmp(Int::LLVMIntNE, inputs, null), initialize, done);
        llvm.at(initialize);
        let (result, status) = fill(inputs);
        llvm.list_ownership(c"free", inputs);
        llvm.go(done);
        llvm.at(done);
        (
            llvm.phi(ptr, vec![null, result], vec![origin, initialize]),
            llvm.phi(llvm.int(32), vec![llvm.status(Fault::Memory), status], vec![origin, initialize]),
        )
    }

    unsafe fn checked_ref_list(
        &self,
        block: BlockId,
        op: &Fallible,
        layout: RefListLayout,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let ptr = llvm.ptr();
        let int = llvm.int(64);
        let v = |id: ValueId| self.values[id.0];
        let n = |value| llvm.c_int(64, value);
        let shared = n(i64::from(self.function.memory.shared_slots.contains(&OwnerSlot::Returned(block))));
        let moved = self.function.memory.moved_list_strings.get(&block).copied();
        let (name, mut types, mut args, output) = match op {
            Fallible::ListNew(_, items) => {
                return self.checked_ref_list_create(block, items, shared, layout);
            }
            Fallible::ListRead(list, index) => {
                let borrow = n(i64::from(self.function.memory.borrowed_list_strings.contains(&block)));
                (c"pyr_native_ref_list_read_layout", vec![ptr, ptr, int, int],
                    vec![self.string_out, v(*list), v(*index), borrow], Some((self.string_out, llvm.value_type(&Ty::Str))))
            }
            Fallible::ListWrite(list, index, item) => {
                self.ref_input(self.ref_list_inputs, 0, *item, moved);
                (c"pyr_native_ref_list_write_layout", vec![ptr, int, ptr],
                    vec![v(*list), v(*index), self.ref_list_inputs], None)
            }
            Fallible::ListAppend(list, item) => {
                self.ref_input(self.ref_list_inputs, 0, *item, moved);
                (c"pyr_native_ref_list_append_layout", vec![ptr, ptr],
                    vec![v(*list), self.ref_list_inputs], None)
            }
            Fallible::ListPop(list, ..) | Fallible::ListPopLast(list) => {
                let index = if let Fallible::ListPop(_, index) = op { v(*index) } else { n(-1) };
                (c"pyr_native_ref_list_pop_layout", vec![ptr, ptr, int],
                    vec![self.string_out, v(*list), index], Some((self.string_out, llvm.value_type(&Ty::Str))))
            }
            Fallible::ListSlice(list, lower, upper, step) => {
                (c"pyr_native_ref_list_slice_layout", vec![ptr, ptr, int, int, int, int],
                    vec![self.list_result, v(*list), v(*lower), v(*upper), n(i64::from(*step)), shared], Some((self.list_result, ptr)))
            }
            _ => unreachable!("verified reference list operation"),
        };
        types.push(int);
        args.push(n(layout as i64));
        let call = llvm.define(name, llvm.int(32), &mut types, false, false);
        let status = llvm.call(call, &mut args);
        let value = output.map_or_else(|| llvm.c_int(8, 0), |(place, ty)| {
            LLVMBuildLoad2(llvm.builder, ty, place, c"ref.list.result".as_ptr())
        });
        (value, status)
    }

    pub(super) unsafe fn move_list_key_to_error(&self, list: ValueId, index: ValueId) -> Option<LLVMValueRef> {
        let llvm = self.llvm;
        let layout = self.reference_list_layouts.values[list.0];
        if !layout.needs_runtime() {
            return None;
        }
        let pop = llvm.define(c"pyr_native_ref_list_pop_layout", llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64)], false, false);
        // The original read checked this index. Its next block has no effects
        // on the local list, and the miss immediately exits the function.
        llvm.call(pop, &mut [self.string_error_pointer(), self.values[list.0],
            self.values[index.0], llvm.c_int(64, layout as i64)]);
        Some(llvm.load(&Ty::Str, self.string_error_pointer()))
    }

    unsafe fn ref_slot_address(
        &self,
        list: LLVMValueRef,
        index: LLVMValueRef,
        layout: RefListLayout,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        let base = LLVMBuildLoad2(llvm.builder, llvm.ptr(), llvm.list_field(list, 0), c"data".as_ptr());
        let mut offset = LLVMBuildMul(llvm.builder, index, llvm.c_int(64, layout.stride()), c"slot.offset".as_ptr());
        LLVMBuildGEP2(llvm.builder, llvm.int(8), base, &mut offset, 1, c"reference.slot".as_ptr())
    }

    unsafe fn packed_layout(&self) -> LLVMTypeRef {
        let llvm = self.llvm;
        llvm.aggregate(&mut [llvm.ptr(), llvm.ptr(), llvm.int(64)])
    }

    unsafe fn range_layout(&self) -> LLVMTypeRef {
        let llvm = self.llvm;
        llvm.aggregate(&mut [llvm.ptr(), llvm.int(32), llvm.int(32)])
    }

    unsafe fn pack_direct(&self, view: LLVMValueRef) -> LLVMValueRef {
        let llvm = self.llvm;
        let length = LLVMBuildShl(llvm.builder, llvm.extract(view, 1), llvm.c_int(64, 5), c"".as_ptr());
        let auxiliary = LLVMBuildShl(llvm.builder, llvm.extract(view, 3), llvm.c_int(64, 34), c"".as_ptr());
        let shape = LLVMBuildOr(llvm.builder, length, llvm.extract(view, 2), c"".as_ptr());
        let shape = LLVMBuildOr(llvm.builder, shape, auxiliary, c"packed.shape".as_ptr());
        llvm.pack(self.packed_layout(), &[llvm.extract(view, 0), llvm.extract(view, strings::STRING_OWNER), shape])
    }

    unsafe fn shared_root(&self, token: LLVMValueRef) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let bits = LLVMBuildPtrToInt(llvm.builder, token, llvm.int(64), c"".as_ptr());
        let stripped = LLVMBuildAnd(llvm.builder, bits, llvm.c_int(64, -2), c"".as_ptr());
        let root = LLVMBuildIntToPtr(llvm.builder, stripped, llvm.ptr(), c"shared.root".as_ptr());
        let is_shared = llvm.icmp(Int::LLVMIntNE,
            LLVMBuildAnd(llvm.builder, bits, llvm.c_int(64, 1), c"".as_ptr()), llvm.c_int(64, 0));
        (root, is_shared)
    }

    unsafe fn whole_view(&self, handle: LLVMValueRef) -> LLVMValueRef {
        let llvm = self.llvm;
        let (root, is_shared) = self.shared_root(handle);
        let descriptor = llvm.choose(is_shared, llvm.byte_offset(root, 8), handle);
        llvm.load(&Ty::Str, descriptor)
    }

    unsafe fn checked_compact_borrow(
        &self,
        list: ValueId,
        index: ValueId,
        layout: RefListLayout,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let list = self.values[list.0];
        let index = self.values[index.0];
        let len = llvm.list_len(list);
        let zero = llvm.c_int(64, 0);
        let negative = llvm.icmp(Int::LLVMIntSLT, index, zero);
        let adjusted = LLVMBuildAdd(llvm.builder, index, len, c"offset".as_ptr());
        let index = llvm.choose(negative, adjusted, index);
        let valid = llvm.icmp(Int::LLVMIntULT, index, len);
        let invalid = LLVMGetInsertBlock(llvm.builder);
        let access = llvm.block(self.target, c"ref.list.in.bounds");
        let done = llvm.block(self.target, c"ref.list.borrowed");
        llvm.branch(valid, access, done);
        llvm.at(access);
        let slot = self.ref_slot_address(list, index, layout);
        let view_ty = llvm.value_type(&Ty::Str);
        let null = LLVMConstNull(llvm.ptr());
        let view = match layout {
            RefListLayout::Whole => {
                let handle = LLVMBuildLoad2(llvm.builder, llvm.ptr(), slot, c"whole.handle".as_ptr());
                let view = self.whole_view(handle);
                LLVMBuildInsertValue(llvm.builder, view, null, strings::STRING_OWNER as u32, c"".as_ptr())
            }
            RefListLayout::Packed => {
                let item = LLVMBuildLoad2(llvm.builder, self.packed_layout(), slot, c"packed.slot".as_ptr());
                let shape = llvm.extract(item, 2);
                let kind = LLVMBuildAnd(llvm.builder, shape, llvm.c_int(64, 31), c"".as_ptr());
                let shifted = LLVMBuildLShr(llvm.builder, shape, llvm.c_int(64, 5), c"".as_ptr());
                let len = LLVMBuildAnd(llvm.builder, shifted, llvm.c_int(64, (1 << 29) - 1), c"".as_ptr());
                let auxiliary = LLVMBuildLShr(llvm.builder, shape, llvm.c_int(64, 34), c"".as_ptr());
                llvm.pack(view_ty, &[llvm.extract(item, 0), len, kind, auxiliary, null])
            }
            RefListLayout::Range => {
                // The caller proved that only length or truth is observed.
                let item = LLVMBuildLoad2(llvm.builder, self.range_layout(), slot, c"range.slot".as_ptr());
                let length = LLVMBuildZExt(llvm.builder, llvm.extract(item, 2), llvm.int(64), c"range.len".as_ptr());
                llvm.pack(view_ty, &[null, length, llvm.c_int(64, 9), zero, null])
            }
            RefListLayout::Wide => {
                let view = LLVMBuildLoad2(llvm.builder, view_ty, slot, c"list.item".as_ptr());
                LLVMBuildInsertValue(llvm.builder, view, null, strings::STRING_OWNER as u32, c"".as_ptr())
            }
            _ => unreachable!("reference list inline borrow"),
        };
        llvm.go(done);
        llvm.at(done);
        (
            llvm.phi(view_ty, vec![LLVMConstNull(view_ty), view], vec![invalid, access]),
            llvm.choose(valid, llvm.c_int(32, 0), llvm.status(Fault::Index)),
        )
    }

    unsafe fn checked_compact_append(
        &self,
        block: BlockId,
        list: ValueId,
        item: ValueId,
        layout: RefListLayout,
        moved: Option<OwnerSlot>,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let target = self.values[list.0];
        let view = self.values[item.0];
        let owner = llvm.extract(view, strings::STRING_OWNER);
        let null = LLVMConstNull(llvm.ptr());
        let ok = llvm.c_int(32, 0);
        let check = llvm.block(self.target, c"ref.list.capacity");
        let grow = llvm.block(self.target, c"ref.list.grow");
        let write = llvm.block(self.target, c"ref.list.publish");
        let failed = llvm.block(self.target, c"ref.list.failed");
        let done = llvm.block(self.target, c"ref.list.appended");
        let mut results = Vec::new();
        let mut from = Vec::new();
        let mut retained = null;
        let payload = if layout == RefListLayout::Whole {
            let data = llvm.extract(view, 0);
            let prefix = LLVMABISizeOfType(llvm.data, llvm.value_type(&Ty::Str));
            let descriptor = llvm.byte_offset(data, -(prefix as i64));
            let empty = llvm.string_literal(&crate::mir::string::StringLiteral::new(""));
            let empty = llvm.byte_offset(llvm.extract(empty, 0), -(prefix as i64));
            let zero_length = llvm.icmp(Int::LLVMIntEQ, llvm.extract(view, 1), llvm.c_int(64, 0));
            let static_handle = llvm.choose(zero_length, empty, descriptor);
            let dynamic = llvm.icmp(Int::LLVMIntNE, owner, null);
            llvm.choose(dynamic, owner, static_handle)
        } else if layout == RefListLayout::Range {
            let representation = self.string_repr(item);
            let length = llvm.extract(view, 1);
            let start = if representation == Representation::Indexed {
                llvm.extract(view, 3)
            } else {
                let (root, _) = self.shared_root(owner);
                let empty = llvm.string_literal(&crate::mir::string::StringLiteral::new(""));
                let zero = llvm.icmp(Int::LLVMIntEQ, length, llvm.c_int(64, 0));
                let empty_data = llvm.extract(empty, 0);
                let prefix = LLVMABISizeOfType(llvm.data, llvm.value_type(&Ty::Str));
                let descriptor = llvm.choose(zero, llvm.byte_offset(empty_data, -(prefix as i64)),
                    llvm.byte_offset(root, 8));
                let base = LLVMBuildLoad2(llvm.builder, llvm.ptr(), descriptor, c"range.root.data".as_ptr());
                let base = LLVMBuildPtrToInt(llvm.builder, base, llvm.int(64), c"".as_ptr());
                let data = LLVMBuildPtrToInt(llvm.builder, llvm.extract(view, 0), llvm.int(64), c"".as_ptr());
                let extent = LLVMBuildSub(llvm.builder, data, base, c"range.byte.start".as_ptr());
                let width = representation.kind().unwrap() & 7;
                let offset = LLVMBuildUDiv(llvm.builder, extent, llvm.c_int(64, width), c"range.start".as_ptr());
                llvm.choose(zero, llvm.c_int(64, 0), offset)
            };
            let start = LLVMBuildTrunc(llvm.builder, start, llvm.int(32), c"".as_ptr());
            let length = LLVMBuildTrunc(llvm.builder, length, llvm.int(32), c"".as_ptr());
            llvm.pack(self.range_layout(), &[owner, start, length])
        } else {
            self.pack_direct(view)
        };
        if layout != RefListLayout::Packed && moved.is_none() {
            let acquire = llvm.block(self.target, c"ref.list.retain");
            let increment = llvm.block(self.target, c"ref.list.increment");
            let slow = llvm.block(self.target, c"ref.list.saturated");
            let origin = LLVMGetInsertBlock(llvm.builder);
            llvm.branch(llvm.icmp(Int::LLVMIntNE, owner, null), acquire, check);
            llvm.at(acquire);
            let (root, _) = self.shared_root(owner);
            let owners = llvm.load(&Ty::Int, root);
            let saturated = llvm.icmp(Int::LLVMIntEQ, owners, llvm.c_int(64, -1));
            llvm.branch(saturated, slow, increment);
            llvm.at(slow);
            let (_, status) = self.checked_ref_list(block, &Fallible::ListAppend(list, item), layout);
            results.push(status);
            from.push(LLVMGetInsertBlock(llvm.builder));
            llvm.go(done);
            llvm.at(increment);
            llvm.store(&Ty::Int, root, LLVMBuildAdd(llvm.builder, owners, llvm.c_int(64, 1), c"".as_ptr()));
            llvm.go(check);
            llvm.at(check);
            retained = llvm.phi(llvm.ptr(), vec![null, owner], vec![origin, increment]);
        } else {
            llvm.go(check);
            llvm.at(check);
        }
        let len = llvm.list_len(target);
        let cap = llvm.load(&Ty::Int, llvm.list_field(target, 2));
        llvm.branch(llvm.icmp(Int::LLVMIntULT, len, cap), write, grow);
        llvm.at(grow);
        let reserve = llvm.define(c"pyr_native_ref_list_reserve_compact", llvm.int(32),
            &mut [llvm.ptr(), llvm.int(64)], false, false);
        let status = llvm.call(reserve, &mut [target, llvm.c_int(64, layout.stride())]);
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, status, ok), write, failed);
        llvm.at(failed);
        if retained != null {
            llvm.list_ownership(c"pyr_native_ref_owner_drop", retained);
        }
        results.push(status);
        from.push(failed);
        llvm.go(done);
        llvm.at(write);
        let slot = self.ref_slot_address(target, len, layout);
        LLVMBuildStore(llvm.builder, payload, slot);
        let next = LLVMBuildAdd(llvm.builder, len, llvm.c_int(64, 1), c"new.len".as_ptr());
        llvm.store(&Ty::Int, llvm.list_field(target, 1), next);
        if let Some(owner) = moved {
            LLVMBuildStore(llvm.builder, null, self.owners[&owner]);
        }
        results.push(ok);
        from.push(write);
        llvm.go(done);
        llvm.at(done);
        (llvm.c_int(8, 0), llvm.phi(llvm.int(32), results, from))
    }

    pub(super) unsafe fn prepare_lists(&mut self) {
        let llvm = self.llvm;
        let mut stored = BTreeSet::new();
        for (index, block) in self.function.blocks.iter().enumerate() {
            if let Some(Term::Try { operation: op @ Fallible::ListWrite(_, _, item), .. }) = &block.end
                && self.ref_list_layout(BlockId(index), op) == Some(RefListLayout::Static)
            {
                stored.insert(*item);
            }
        }
        for (index, block) in self.function.blocks.iter().enumerate() {
            if let Some(Term::Try { operation: op @ Fallible::ListRead(..), success, .. }) = &block.end
                && stored.contains(&self.function.blocks[success.0].params[0])
                && self.ref_list_layout(BlockId(index), op) == Some(RefListLayout::Static)
            {
                // The verified success edge dominates each use of this payload.
                // Capture the immutable descriptor itself, never the mutable slot address.
                let value = self.function.blocks[success.0].params[0];
                let slot = LLVMBuildAlloca(llvm.builder, llvm.ptr(), c"list.static.read".as_ptr());
                self.static_list_read_slots.insert(value, slot);
            }
        }
        if llvm.reference_lists && self.function.values.contains(&Ty::List(ListElement::Str)) {
            let count = self.function.blocks.iter().filter_map(|block| {
                match &block.end {
                    Some(Term::Try { operation: Fallible::ListNew(ListElement::Str, items), .. }) => Some(items.len()),
                    _ => None,
                }
            }).max().unwrap_or(0).clamp(1, REF_LIST_LITERAL_STACK_LIMIT);
            self.ref_list_inputs = LLVMBuildArrayAlloca(llvm.builder, self.ref_input_type(),
                llvm.c_int(64, count as i64), c"ref.list.inputs".as_ptr());
            if self.string_out.is_null() {
                self.string_out = LLVMBuildAlloca(llvm.builder, llvm.value_type(&Ty::Str),
                    c"ref.list.item".as_ptr());
            }
        }
        for (&id, &capacity) in self.function.memory.stack_lists.iter()
            .chain(&self.function.memory.managed_stack_lists)
            .chain(&self.function.memory.bounded_argument_lists)
        {
            let Some(Term::Try { success, .. }) = &self.function.blocks[id.0].end else {
                unreachable!("verified stack list")
            };
            let result = self.function.blocks[success.0].params[0];
            let Ty::List(element) = self.function.values[result.0]
            else {
                unreachable!("verified stack list representation")
            };
            let descriptor =
                LLVMBuildAlloca(llvm.builder, llvm.list_layout(), c"list.stack".as_ptr());
            let storage = if capacity == 0 {
                LLVMConstNull(llvm.ptr())
            } else if self.function.memory.managed_stack_lists.contains_key(&id) && element == ListElement::Str {
                let layout = self.reference_list_layouts.values[result.0];
                let data = LLVMBuildArrayAlloca(llvm.builder, llvm.int(8),
                    llvm.c_int(64, capacity as i64 * layout.stride()), c"list.ref.elements".as_ptr());
                LLVMSetAlignment(data, 8);
                data
            } else {
                LLVMBuildArrayAlloca(
                    llvm.builder,
                    llvm.memory_type(&self.list_slot_type(element,
                        self.reference_list_layouts.values.get(result.0).copied().unwrap_or_default())),
                    llvm.c_int(64, capacity as i64),
                    c"list.elements".as_ptr(),
                )
            };
            self.stack_lists.insert(id, (descriptor, storage));
        }
        for (&id, &capacity) in &self.function.memory.list_stack_call_slots {
            let Some(Term::Try { success, .. }) = &self.function.blocks[id.0].end else {
                unreachable!()
            };
            let Ty::List(element) =
                self.function.values[self.function.blocks[success.0].params[0].0]
            else {
                unreachable!("verified caller list layout")
            };
            let storage = LLVMBuildArrayAlloca(
                llvm.builder,
                llvm.memory_type(&self.list_slot_type(element, RefListLayout::default())),
                llvm.c_int(64, capacity as i64),
                c"list.out.elements".as_ptr(),
            );
            self.list_call_data.insert(id, storage);
        }
        if self.function.memory.list_out_stack_capacity.is_some() {
            let out = self.out_pointer();
            let data = LLVMBuildLoad2(
                llvm.builder,
                llvm.ptr(),
                llvm.list_field(out, 0),
                c"caller.buffer".as_ptr(),
            );
            self.list_out_preallocated = llvm.icmp(Int::LLVMIntNE, data, LLVMConstNull(llvm.ptr()));
        }
        if self
            .function
            .values
            .iter()
            .any(|ty| matches!(ty, Ty::List(_)))
        {
            self.list_result = LLVMBuildAlloca(llvm.builder, llvm.int(64), c"list.result".as_ptr());
        }
    }

    pub(super) unsafe fn checked_list(
        &self,
        block: BlockId,
        op: &Fallible,
    ) -> (LLVMValueRef, LLVMValueRef) {
        if let Fallible::ListWrite(list, _, item) | Fallible::ListAppend(list, item) = op
            && self.function.values[list.0] == Ty::List(ListElement::ByteArray)
        {
            let llvm = self.llvm;
            let valid = llvm.icmp(Int::LLVMIntULE, self.values[item.0], llvm.c_int(64, 255));
            let invalid = LLVMGetInsertBlock(llvm.builder);
            let process = llvm.block(self.target, c"bytearray.write");
            let done = llvm.block(self.target, c"bytearray.write.done");
            llvm.branch(valid, process, done);
            llvm.at(process);
            let (_, status) = self.checked_list_storage(block, op);
            let end = LLVMGetInsertBlock(llvm.builder);
            llvm.go(done);
            llvm.at(done);
            return (llvm.c_int(8, 0),
                llvm.phi(llvm.int(32), vec![llvm.status(Fault::Value), status], vec![invalid, end]));
        }
        self.checked_list_storage(block, op)
    }

    unsafe fn checked_list_storage(
        &self,
        block: BlockId,
        op: &Fallible,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let layout = self.ref_list_layout(block, op);
        if let Some(layout) = layout
            && layout.needs_runtime()
            && !(layout == RefListLayout::Whole && matches!(op, Fallible::ListPop(..) | Fallible::ListPopLast(..)))
            && !self.function.memory.stack_lists.contains_key(&block) {
            if let Fallible::ListRead(list, index) = op
                && self.function.memory.borrowed_list_strings.contains(&block)
            {
                let Some(Term::Try { success, .. }) = &self.function.blocks[block.0].end else { unreachable!() };
                let next = &self.function.blocks[success.0];
                let body_access = matches!(&next.end, Some(Term::Try {
                    operation: Fallible::Print(read), ..
                }) if *read == next.params[0]) || self.function.memory.borrowed_record_dict_keys.contains_key(success);
                if layout != RefListLayout::Range || !body_access {
                    return self.checked_compact_borrow(*list, *index, layout);
                }
            }
            if let Fallible::ListAppend(list, item) = op {
                let moved = self.function.memory.moved_list_strings.get(&block).copied();
                let representation = self.string_repr(*item);
                if layout == RefListLayout::Whole || (layout == RefListLayout::Packed && moved.is_some())
                    || (layout == RefListLayout::Range && (representation.fixed() || representation == Representation::Indexed))
                {
                    return self.checked_compact_append(block, *list, *item, layout, moved);
                }
            }
            return self.checked_ref_list(block, op, layout);
        }
        let layout = layout.unwrap_or_default();
        let llvm = self.llvm;
        let value = |id: ValueId| self.values[id.0];
        let element = |list: ValueId| match self.function.values[list.0] {
            Ty::List(element) => element,
            _ => unreachable!("verified list operand"),
        };
        let ok = llvm.c_int(32, 0);
        let unit = llvm.c_int(8, 0);
        let shared = llvm.c_int(
            64,
            i64::from(
                self.function
                    .memory
                    .shared_slots
                    .contains(&OwnerSlot::Returned(block)),
            ),
        );
        match op {
            Fallible::ListNew(element, items) => {
                let count = llvm.c_int(64, items.len() as i64);
                if let Some(&(list, data)) = self.stack_lists.get(&block) {
                    LLVMBuildStore(llvm.builder, data, llvm.list_field(list, 0));
                    let capacity = self.function.memory.stack_lists.get(&block)
                        .or_else(|| self.function.memory.bounded_argument_lists.get(&block))
                        .copied().unwrap_or(items.len());
                    llvm.store(&Ty::Int, llvm.list_field(list, 2), llvm.c_int(64, capacity as i64));
                    self.initialize_list(block, list, *element, layout, items, count);
                    return (list, ok);
                }
                let stride = llvm.c_int(64, self.list_stride(*element, layout));
                let (list, status) = if self.function.memory.list_out == Some(block) {
                    let list = self.out_pointer();
                    let init = llvm.define(
                        c"pyr_native_list_init",
                        llvm.int(32),
                        &mut [llvm.ptr(), llvm.int(64), llvm.int(64)],
                        false,
                        false,
                    );
                    if self.function.memory.list_out_stack_capacity.is_some() {
                        let source = LLVMGetInsertBlock(llvm.builder);
                        let allocate = llvm.block(self.target, c"list.out.allocate");
                        let ready = llvm.block(self.target, c"list.out.ready");
                        llvm.branch(self.list_out_preallocated, ready, allocate);
                        llvm.at(allocate);
                        let status = llvm.call(init, &mut [list, count, stride]);
                        llvm.go(ready);
                        llvm.at(ready);
                        (
                            list,
                            llvm.phi(llvm.int(32), vec![ok, status], vec![source, allocate]),
                        )
                    } else {
                        (list, llvm.call(init, &mut [list, count, stride]))
                    }
                } else {
                    let allocate = llvm.define(
                        c"pyr_native_list_new",
                        llvm.int(32),
                        &mut [llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)],
                        false,
                        false,
                    );
                    let capacity = if self.reference_list_layouts.small_static_reserve.contains(&block) {
                        llvm.c_int(64, 4)
                    } else {
                        count
                    };
                    let status =
                        llvm.call(allocate, &mut [self.list_result, capacity, stride, shared]);
                    (
                        LLVMBuildLoad2(
                            llvm.builder,
                            llvm.ptr(),
                            self.list_result,
                            c"list".as_ptr(),
                        ),
                        status,
                    )
                };
                let initialize = llvm.block(self.target, c"list.initialize");
                let done = llvm.block(self.target, c"list.allocated");
                llvm.branch(llvm.icmp(Int::LLVMIntEQ, status, ok), initialize, done);
                llvm.at(initialize);
                self.initialize_list(block, list, *element, layout, items, count);
                llvm.go(done);
                llvm.at(done);
                (list, status)
            }
            Fallible::ListRead(list, index)
            | Fallible::ListWrite(list, index, _)
            | Fallible::ListPop(list, index) => {
                let element = element(*list);
                let ty = self.list_slot_type(element, layout);
                let list = value(*list);
                let index = value(*index);
                let len = llvm.list_len(list);
                let negative = llvm.icmp(Int::LLVMIntSLT, index, llvm.c_int(64, 0));
                let adjusted = LLVMBuildAdd(llvm.builder, index, len, c"offset".as_ptr());
                let index = llvm.choose(negative, adjusted, index);
                let valid = llvm.icmp(Int::LLVMIntULT, index, len);
                let invalid = LLVMGetInsertBlock(llvm.builder);
                let access = llvm.block(self.target, c"list.in.bounds");
                let done = llvm.block(self.target, c"list.access");
                llvm.branch(valid, access, done);
                llvm.at(access);
                let place = llvm.list_element(&ty, list, index);
                let out = match op {
                    Fallible::ListWrite(_, _, input) => {
                        let input = self.list_stored_value(layout, *input);
                        if matches!(element, ListElement::Record(_)) || element.nested() {
                            self.replace_record_slot(block, element, place, input);
                        } else {
                            llvm.store(&ty, place, input);
                        }
                        unit
                    }
                    Fallible::ListPop(..) => {
                        let old = llvm.list_load(&ty, place);
                        let last =
                            LLVMBuildSub(llvm.builder, len, llvm.c_int(64, 1), c"new.len".as_ptr());
                        let tail = LLVMBuildSub(llvm.builder, last, index, c"tail".as_ptr());
                        let stride = llvm.c_int(64, self.list_stride(element, layout));
                        let source = llvm.byte_offset(place, self.list_stride(element, layout));
                        let bytes =
                            LLVMBuildMul(llvm.builder, tail, stride, c"tail.bytes".as_ptr());
                        let align = LLVMABIAlignmentOfType(llvm.data, llvm.memory_type(&ty));
                        LLVMBuildMemMove(llvm.builder, place, align, source, align, bytes);
                        llvm.store(&Ty::Int, llvm.list_field(list, 1), last);
                        self.list_read_value(element, layout, old)
                    }
                    Fallible::ListRead(..) => {
                        let item = llvm.list_load(&ty, place);
                        if element.nested() && self.owners.contains_key(&OwnerSlot::Returned(block)) {
                            llvm.call(self.heap.unwrap().shared.unwrap().0, &mut [item]);
                        } else if matches!(element, ListElement::Record(_))
                            && self.function.memory.shared_slots.contains(&OwnerSlot::Returned(block))
                        {
                            llvm.call(self.heap.unwrap().shared.unwrap().0, &mut [item]);
                        }
                        let Some(Term::Try { success, .. }) = &self.function.blocks[block.0].end else {
                            unreachable!("verified list read");
                        };
                        if let Some(&slot) = self.static_list_read_slots.get(&self.function.blocks[success.0].params[0]) {
                            LLVMBuildStore(llvm.builder, item, slot);
                        }
                        self.list_read_value(element, layout, item)
                    }
                    _ => unreachable!("verified list access"),
                };
                let accessed = LLVMGetInsertBlock(llvm.builder);
                llvm.go(done);
                llvm.at(done);
                let payload_ty = LLVMTypeOf(out);
                let payload = llvm.phi(
                    payload_ty,
                    vec![LLVMConstNull(payload_ty), out],
                    vec![invalid, accessed],
                );
                (
                    payload,
                    llvm.choose(valid, ok, llvm.c_int(32, Fault::Index as i64)),
                )
            }
            Fallible::ListAppend(list, input) => {
                let element = element(*list);
                let list = value(*list);
                if let Some(&(_, _, pop, _)) = self.function.memory.record_appends_with_spare.get(&block) {
                    let index = llvm.load(&Ty::Int, self.record_pop_lengths[&pop].0);
                    self.write_appended_list_slot(block, list, index, element, layout, *input);
                    return (unit, ok);
                }
                let len = llvm.list_len(list);
                if self.function.memory.bounded_record_appends.contains(&block) {
                    self.write_appended_list_slot(block, list, len, element, layout, *input);
                    return (unit, ok);
                }
                let cap = llvm.load(&Ty::Int, llvm.list_field(list, 2));
                let grow = llvm.block(self.target, c"list.grow");
                let write = llvm.block(self.target, c"list.append");
                let done = llvm.block(self.target, c"list.append.done");
                llvm.branch(llvm.icmp(Int::LLVMIntULT, len, cap), write, grow);
                llvm.at(grow);
                let reserve = llvm.define(
                    c"pyr_native_list_reserve_one",
                    llvm.int(32),
                    &mut [llvm.ptr(), llvm.int(64)],
                    false,
                    false,
                );
                let status = llvm.call(reserve, &mut [list, llvm.c_int(64, self.list_stride(element, layout))]);
                llvm.branch(llvm.icmp(Int::LLVMIntEQ, status, ok), write, done);
                llvm.at(write);
                // Load the pointer after reserve even when the allocator grew in place.
                self.write_appended_list_slot(block, list, len, element, layout, *input);
                llvm.go(done);
                llvm.at(done);
                (
                    unit,
                    llvm.phi(llvm.int(32), vec![status, ok], vec![grow, write]),
                )
            }
            Fallible::ListPopLast(list) => {
                let element = element(*list);
                let ty = self.list_slot_type(element, layout);
                let list = value(*list);
                let len = llvm.list_len(list);
                let valid = llvm.icmp(Int::LLVMIntNE, len, llvm.c_int(64, 0));
                let empty = LLVMGetInsertBlock(llvm.builder);
                let pop = llvm.block(self.target, c"list.pop.last");
                let done = llvm.block(self.target, c"list.pop.done");
                llvm.branch(valid, pop, done);
                llvm.at(pop);
                let last = LLVMBuildSub(llvm.builder, len, llvm.c_int(64, 1), c"new.len".as_ptr());
                let item = self.list_read_value(element, layout, llvm.guarded_list_load(&ty, list, last));
                llvm.store(&Ty::Int, llvm.list_field(list, 1), last);
                llvm.go(done);
                llvm.at(done);
                let payload_ty = LLVMTypeOf(item);
                let payload = llvm.phi(
                    payload_ty,
                    vec![LLVMConstNull(payload_ty), item],
                    vec![empty, pop],
                );
                (
                    payload,
                    llvm.choose(valid, ok, llvm.c_int(32, Fault::Index as i64)),
                )
            }
            Fallible::ListSlice(list, lower, upper, step) => {
                if self.function.memory.record_list_mode(&self.function.values[list.0]) == Some(RecordListMode::Shared) {
                    if matches!(element(*list), ListElement::Record(class)
                        if self.record_field_releases.contains_key(&class))
                    {
                        let slice = llvm.define(c"pyr_native_compound_list_slice", llvm.int(32),
                            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64), llvm.int(64), llvm.ptr()],
                            false, false);
                        let out = if self.function.memory.list_out == Some(block) {
                            self.out_pointer()
                        } else {
                            LLVMConstNull(llvm.ptr())
                        };
                        let status = llvm.call(slice, &mut [self.list_result, value(*list), value(*lower), value(*upper),
                            llvm.c_int(64, i64::from(*step)), shared, out]);
                        let result = LLVMBuildLoad2(llvm.builder, llvm.ptr(), self.list_result, c"slice".as_ptr());
                        return (result, status);
                    }
                    if self.function.memory.list_out == Some(block) {
                        let slice = llvm.define(c"pyr_native_record_list_slice_to", llvm.int(32),
                            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64)], false, false);
                        let result = self.out_pointer();
                        let status = llvm.call(slice, &mut [result, value(*list), value(*lower), value(*upper)]);
                        return (result, status);
                    }
                    let slice = llvm.define(c"pyr_native_record_list_slice", llvm.int(32),
                        &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64), llvm.int(64)], false, false);
                    let status = llvm.call(slice, &mut [self.list_result, value(*list), value(*lower), value(*upper),
                        llvm.c_int(64, i64::from(*step)), shared]);
                    let result = LLVMBuildLoad2(llvm.builder, llvm.ptr(), self.list_result, c"slice".as_ptr());
                    return (result, status);
                }
                if let Some(&(result, data)) = self.stack_lists.get(&block) {
                    let source = value(*list);
                    let element = element(*list);
                    let len = llvm.list_len(source);
                    let clamp =
                        |index| llvm.choose(llvm.icmp(Int::LLVMIntULT, index, len), index, len);
                    let first = clamp(value(*lower));
                    let end = clamp(value(*upper));
                    let count = LLVMBuildSub(llvm.builder, end, first, c"slice.len".as_ptr());
                    let copy = llvm.block(self.target, c"list.slice.copy");
                    let done = llvm.block(self.target, c"list.slice.ready");
                    llvm.branch(
                        llvm.icmp(Int::LLVMIntNE, count, llvm.c_int(64, 0)),
                        copy,
                        done,
                    );
                    llvm.at(copy);
                    let ty = self.list_slot_type(element, layout);
                    let align = LLVMABIAlignmentOfType(llvm.data, llvm.memory_type(&ty));
                    let bytes = LLVMBuildMul(
                        llvm.builder,
                        count,
                        llvm.c_int(64, self.list_stride(element, layout)),
                        c"slice.bytes".as_ptr(),
                    );
                    LLVMBuildMemCpy(
                        llvm.builder,
                        data,
                        align,
                        llvm.list_element(&ty, source, first),
                        align,
                        bytes,
                    );
                    llvm.go(done);
                    llvm.at(done);
                    LLVMBuildStore(llvm.builder, data, llvm.list_field(result, 0));
                    llvm.store(&Ty::Int, llvm.list_field(result, 1), count);
                    llvm.store(
                        &Ty::Int,
                        llvm.list_field(result, 2),
                        llvm.c_int(64, self.function.memory.stack_lists[&block] as i64),
                    );
                    return (result, ok);
                }
                let slice = llvm.define(
                    c"pyr_native_list_slice",
                    llvm.int(32),
                    &mut [
                        llvm.ptr(),
                        llvm.ptr(),
                        llvm.int(64),
                        llvm.int(64),
                        llvm.int(64),
                        llvm.int(64),
                        llvm.int(64),
                    ],
                    false,
                    false,
                );
                let status = llvm.call(
                    slice,
                    &mut [
                        self.list_result,
                        value(*list),
                        value(*lower),
                        value(*upper),
                        llvm.c_int(64, self.list_stride(element(*list), layout)),
                        llvm.c_int(64, i64::from(*step)),
                        shared,
                    ],
                );
                let slice = LLVMBuildLoad2(llvm.builder, llvm.ptr(), self.list_result, c"slice".as_ptr());
                if element(*list).nested() {
                    self.retain_nested_slice(slice, status, element(*list).ty());
                }
                (slice, status)
            }
            _ => unreachable!("verified list operation"),
        }
    }

    unsafe fn retain_nested_slice(&self, slice: LLVMValueRef, status: LLVMValueRef, ty: Ty) {
        let llvm = self.llvm;
        let origin = LLVMGetInsertBlock(llvm.builder);
        let scan = llvm.block(self.target, c"nested.slice.scan");
        let item = llvm.block(self.target, c"nested.slice.item");
        let done = llvm.block(self.target, c"nested.slice.done");
        llvm.checked_branch(llvm.icmp(Int::LLVMIntEQ, status, llvm.c_int(32, 0)), scan, done);
        llvm.at(scan);
        let index = LLVMBuildPhi(llvm.builder, llvm.int(64), c"nested.slice.index".as_ptr());
        llvm.branch(llvm.icmp(Int::LLVMIntULT, index, llvm.list_len(slice)), item, done);
        llvm.at(item);
        let inner = llvm.guarded_list_load(&ty, slice, index);
        llvm.call(self.heap.unwrap().shared.unwrap().0, &mut [inner]);
        let next = LLVMBuildAdd(llvm.builder, index, llvm.c_int(64, 1), c"nested.slice.next".as_ptr());
        LLVMAddIncoming(index, [llvm.c_int(64, 0), next].as_mut_ptr(), [origin, item].as_mut_ptr(), 2);
        llvm.go(scan);
        llvm.at(done);
    }

    pub(super) unsafe fn write_appended_list_slot(
        &self, block: BlockId, list: LLVMValueRef, len: LLVMValueRef,
        element: ListElement, layout: RefListLayout, input: ValueId,
    ) {
        let llvm = self.llvm;
        let ty = self.list_slot_type(element, layout);
        let input = self.list_stored_value(layout, input);
        self.prepare_record_slot(block, element, 0, input);
        llvm.store(&ty, llvm.list_element(&ty, list, len), input);
        let next = LLVMBuildAdd(llvm.builder, len, llvm.c_int(64, 1), c"new.len".as_ptr());
        llvm.store(&Ty::Int, llvm.list_field(list, 1), next);
    }

    unsafe fn initialize_list(
        &self,
        block: BlockId,
        list: LLVMValueRef,
        element: ListElement,
        layout: RefListLayout,
        items: &[ValueId],
        count: LLVMValueRef,
    ) {
        let llvm = self.llvm;
        let ty = self.list_slot_type(element, layout);
        for (index, item) in items.iter().enumerate() {
            let address = llvm.list_element(&ty, list, llvm.c_int(64, index as i64));
            let input = self.list_stored_value(layout, *item);
            if !self.function.memory.stack_field_collections.contains(&block) {
                self.prepare_record_slot(block, element, index, input);
            }
            llvm.store(&ty, address, input);
        }
        llvm.store(&Ty::Int, llvm.list_field(list, 1), count);
    }
}

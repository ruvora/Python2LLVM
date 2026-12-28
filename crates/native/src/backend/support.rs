//! Low-level platform operations and the explicit, opt-in bridge fixture.
use super::*;
use crate::{ContainerFieldLayout, DictValue};

impl Module {
    pub(super) unsafe fn retain_container_field(&self, layout: ContainerFieldLayout, pointer: LLVMValueRef) {
        match layout {
            ContainerFieldLayout::List | ContainerFieldLayout::StringList | ContainerFieldLayout::RecordList(_)
            | ContainerFieldLayout::NestedList(_) => {
                self.list_ownership(c"pyr_native_list_retain", pointer);
            }
            ContainerFieldLayout::IntegerDict => self.dict_ownership(c"pyr_native_dict_retain", pointer),
            ContainerFieldLayout::StringDict => self.dict_ownership(c"pyr_native_strdict_retain", pointer),
            ContainerFieldLayout::StringValueDict => self.dict_ownership(c"pyr_native_strrefdict_retain", pointer),
            ContainerFieldLayout::NestedDict(_) => self.dict_ownership(c"pyr_native_strrecord_dict_retain", pointer),
            ContainerFieldLayout::RecordDict(kind) => self.dict_ownership(
                FunctionEmitter::record_dictionary_symbol(kind, c"pyr_native_record_dict_retain",
                    c"pyr_native_strrecord_dict_retain"), pointer),
        }
    }

    pub(super) unsafe fn release_container_field(&self, layout: ContainerFieldLayout, pointer: LLVMValueRef,
        record_releases: &BTreeMap<usize, Callee>) {
        match layout {
            ContainerFieldLayout::List => self.list_ownership(c"pyr_native_list_release", pointer),
            ContainerFieldLayout::StringList => self.release_string_list(pointer,
                self.field_string_list_layout, c"pyr_native_ref_list_release_layout"),
            ContainerFieldLayout::IntegerDict => self.dict_ownership(c"pyr_native_dict_release", pointer),
            ContainerFieldLayout::StringDict => self.dict_ownership(c"pyr_native_strdict_release", pointer),
            ContainerFieldLayout::StringValueDict => self.dict_ownership(c"pyr_native_strrefdict_release", pointer),
            ContainerFieldLayout::NestedList(element) => {
                let release = self.descriptor_release(&Ty::List(element), record_releases);
                self.call(release, &mut [pointer]);
            }
            ContainerFieldLayout::NestedDict(kind) => {
                let release = self.descriptor_release(&Ty::Dict(kind), record_releases);
                self.call(release, &mut [pointer]);
            }
            ContainerFieldLayout::RecordList(class) => {
                if let Some(&release) = record_releases.get(&class) {
                    self.release_compound_container(pointer, class, release, None, true, false);
                } else {
                    self.release_record_list_storage(pointer, RecordListMode::Shared, true);
                }
            }
            ContainerFieldLayout::RecordDict(kind) => {
                let class = kind.record_class().expect("verified dictionary value class");
                if let Some(&release) = record_releases.get(&class) {
                    self.release_compound_container(pointer, class, release, Some(kind), true, false);
                } else {
                    self.release_record_dict_storage(kind, pointer, RecordListMode::Shared, true);
                }
            }
        }
    }

    pub(super) unsafe fn release_string_list(&self, pointer: LLVMValueRef, layout: RefListLayout,
        name: &CStr) {
        let release = self.define(name, LLVMVoidTypeInContext(self.context),
            &mut [self.ptr(), self.int(64)], false, false);
        self.call(release, &mut [pointer, self.c_int(64, layout as i64)]);
    }

    pub(super) unsafe fn release_record_list_storage(&self, pointer: LLVMValueRef, mode: RecordListMode,
        shared: bool) {
        let release = self.define(c"pyr_native_record_list_drop", LLVMVoidTypeInContext(self.context),
            &mut [self.ptr(), self.int(64), self.int(64)], false, false);
        self.call(release, &mut [pointer, self.c_int(64, i64::from(mode == RecordListMode::Shared)),
            self.c_int(64, i64::from(shared))]);
    }

    pub(super) unsafe fn release_record_dict_storage(&self, kind: DictValue, pointer: LLVMValueRef,
        mode: RecordListMode, shared: bool) {
        let name = match (kind.string_key(), shared) {
            (false, false) => c"pyr_native_record_dict_drop",
            (false, true) => c"pyr_native_record_dict_release",
            (true, false) => c"pyr_native_strrecord_dict_drop",
            (true, true) => c"pyr_native_strrecord_dict_release",
        };
        let release = self.define(name, LLVMVoidTypeInContext(self.context),
            &mut [self.ptr(), self.int(32)], false, false);
        self.call(release, &mut [pointer, self.c_int(32, mode as i64)]);
    }

    pub(super) unsafe fn drop_string_owner_if_present(&self, pointer: LLVMValueRef) {
        let drop_owner = self.define(c"pyr_native_drop_string_owner_if_present",
            LLVMVoidTypeInContext(self.context), &mut [self.ptr()], true, false);
        if LLVMCountBasicBlocks(drop_owner.function) == 0 {
            let original = LLVMGetInsertBlock(self.builder);
            let entry = self.block(drop_owner, c"entry");
            let drop = self.block(drop_owner, c"drop");
            let done = self.block(drop_owner, c"done");
            let owner = LLVMGetParam(drop_owner.function, 0);
            let kind = LLVMGetEnumAttributeKindForName(c"alwaysinline".as_ptr(), 12);
            LLVMAddAttributeAtIndex(drop_owner.function, u32::MAX,
                LLVMCreateEnumAttribute(self.context, kind, 0));
            self.at(entry);
            self.branch(self.icmp(Int::LLVMIntEQ, owner, LLVMConstNull(self.ptr())), done, drop);
            self.at(drop);
            self.list_ownership(c"pyr_native_ref_owner_drop", owner);
            self.go(done);
            self.at(done);
            LLVMBuildRetVoid(self.builder);
            self.at(original);
        }
        self.call(drop_owner, &mut [pointer]);
    }

    pub(super) unsafe fn byte_offset(&self, address: LLVMValueRef, offset: i64) -> LLVMValueRef {
        LLVMBuildGEP2(
            self.builder,
            self.int(8),
            address,
            &mut self.c_int(64, offset),
            1,
            c"".as_ptr(),
        )
    }

    pub(super) unsafe fn shared_memory(&self, free: Callee) -> (Callee, Callee) {
        let void = LLVMVoidTypeInContext(self.context);
        let retain = self.define(c"pyr_native_retain", void, &mut [self.ptr()], true, false);
        let release = self.define(c"pyr_native_release", void, &mut [self.ptr()], true, false);
        self.at(self.block(retain, c"entry"));
        let header = self.byte_offset(LLVMGetParam(retain.function, 0), -8);
        let count = LLVMBuildLoad2(self.builder, self.int(64), header, c"count".as_ptr());
        let next = LLVMBuildAdd(self.builder, count, self.c_int(64, 1), c"".as_ptr());
        LLVMBuildStore(self.builder, next, header);
        LLVMBuildRetVoid(self.builder);

        self.shared_release_body(release, free, |_| {});
        (retain, release)
    }

    unsafe fn shared_release_body(
        &self,
        release: Callee,
        free: Callee,
        drop_fields: impl FnOnce(LLVMValueRef),
    ) {
        let address = LLVMGetParam(release.function, 0);
        let entry = self.block(release, c"entry");
        let drop = self.block(release, c"decrement");
        let last = self.block(release, c"last");
        let done = self.block(release, c"done");
        self.at(entry);
        self.branch(
            self.icmp(Int::LLVMIntEQ, address, LLVMConstNull(self.ptr())),
            done,
            drop,
        );
        self.at(drop);
        let header = self.byte_offset(address, -8);
        let count = LLVMBuildLoad2(self.builder, self.int(64), header, c"count".as_ptr());
        let next = LLVMBuildSub(self.builder, count, self.c_int(64, 1), c"".as_ptr());
        LLVMBuildStore(self.builder, next, header);
        self.branch(
            self.icmp(Int::LLVMIntEQ, next, self.c_int(64, 0)),
            last,
            done,
        );
        self.at(last);
        drop_fields(address);
        self.call(free, &mut [header]);
        self.go(done);
        self.at(done);
        LLVMBuildRetVoid(self.builder);
    }

    pub(super) unsafe fn record_field_releases(
        &self,
        plan: &VerifiedMir,
        free: Callee,
        leaf_release: Callee,
    ) -> BTreeMap<usize, Callee> {
        let mut releases = BTreeMap::new();
        let mut live_classes = BTreeSet::new();
        let restrict = !plan.entry().memory.field_containers.is_empty()
            || plan.records().iter().any(|record| record.fields.iter().any(|(_, ty)| ty.string_storage()));
        if restrict {
            for (index, function) in plan.functions().iter().chain(std::iter::once(plan.entry())).enumerate() {
                if !plan.is_live(index) {
                    continue;
                }
                for ty in function.values.iter().chain(&function.params).chain(std::iter::once(&function.result)) {
                    let ty = ty.optional_payload().unwrap_or(ty);
                    if let Ty::Record(class) = ty {
                        live_classes.insert(*class);
                    } else {
                        live_classes.extend(crate::mir::storage_record_class(ty));
                    }
                }
            }
            for class in (0..plan.records().len()).rev() {
                if live_classes.contains(&class) {
                    for (_, ty) in &plan.records()[class].fields {
                        let ty = ty.optional_payload().unwrap_or(ty);
                        if let Ty::Record(child) = ty {
                            live_classes.insert(*child);
                        } else {
                            live_classes.extend(crate::mir::storage_record_class(ty));
                        }
                    }
                }
            }
        }
        for (class, (record, fields)) in plan.records().iter().zip(plan.record_field_modes()).enumerate() {
            if fields.is_empty() || (restrict && !live_classes.contains(&class)) {
                continue;
            }
            let name = CString::new(format!("pyr_native_record_fields_release_{class}")).unwrap();
            let release = self.define(&name, LLVMVoidTypeInContext(self.context), &mut [self.ptr()], true, false);
            self.shared_release_body(release, free, |parent| {
                for (field, _) in record.initializers.iter().rev() {
                    if fields.get(field) != Some(&RecordListMode::Shared) {
                        continue;
                    }
                    let ty = &record.fields[*field].1;
                    let slot = self.record_field_address(class, parent, *field);
                    let pointer = self.load(ty, slot);
                    if ty.optional_payload().is_some() {
                        self.release_optional_owner(ty, self.optional_owner(ty, pointer), &releases, Some(leaf_release));
                    } else if *ty == Ty::Str {
                        self.drop_string_owner_if_present(self.extract(pointer, super::strings::STRING_OWNER));
                    } else if let Ty::Record(child) = ty {
                        let drop_child = releases.get(child).copied().unwrap_or(leaf_release);
                        self.call(drop_child, &mut [pointer]);
                    } else {
                        self.release_container_field(ty.container_field_layout().expect("verified field layout"),
                            pointer, &releases);
                    }
                }
            });
            releases.insert(class, release);
        }
        releases
    }

    pub(super) unsafe fn descriptor_release(&self, ty: &Ty, record_releases: &BTreeMap<usize, Callee>) -> Callee {
        if *ty == Ty::List(ListElement::Int) {
            return self.define(c"pyr_native_list_release", LLVMVoidTypeInContext(self.context),
                &mut [self.ptr()], false, false);
        }
        let (name, dict) = match *ty {
            Ty::List(ListElement::IntList) => ("nested_int_list".to_owned(), None),
            Ty::List(ListElement::StrRecordDict(class)) => (format!("nested_dict_list_{class}"), None),
            Ty::Dict(kind @ DictValue::StrRecordList(class)) => (format!("nested_list_dict_{class}"), Some(kind)),
            Ty::List(ListElement::Record(class)) => (format!("nested_inner_list_{class}"), None),
            Ty::Dict(DictValue::StrRecord(class)) => (format!("nested_inner_dict_{class}"), None),
            _ => unreachable!("verified nested descriptor type"),
        };
        let name = CString::new(format!("pyr_native_{name}_release")).unwrap();
        if let Some(element) = ty.nested_element() {
            let release = self.descriptor_release(&element, record_releases);
            return self.container_slots_cleanup(&name, element, release, dict, true, false);
        }
        let drop = self.define(&name, LLVMVoidTypeInContext(self.context), &mut [self.ptr()], true, false);
        if LLVMCountBasicBlocks(drop.function) == 0 {
            let original = LLVMGetInsertBlock(self.builder);
            self.at(self.block(drop, c"entry"));
            let descriptor = LLVMGetParam(drop.function, 0);
            self.release_container_field(ty.container_field_layout().unwrap(), descriptor, record_releases);
            LLVMBuildRetVoid(self.builder);
            self.at(original);
        }
        drop
    }

    /// Destroy live values with the exact class's release routine, then hand
    /// only the descriptor, buffers and any string keys back to C.
    pub(super) unsafe fn release_compound_container(
        &self, pointer: LLVMValueRef, class: usize, release: Callee,
        dict: Option<DictValue>, shared: bool, clear_only: bool,
    ) {
        let storage = match dict {
            Some(kind) if kind.string_key() => "strdict",
            Some(_) => "dict",
            None => "list",
        };
        let name = CString::new(format!(
            "pyr_native_record_fields_{storage}_{}_{}_{}", class, u8::from(shared), u8::from(clear_only)
        )).unwrap();
        let drop = self.container_slots_cleanup(&name, Ty::Record(class), release, dict, shared, clear_only);
        self.call(drop, &mut [pointer]);
    }

    unsafe fn container_slots_cleanup(&self, name: &CStr, ty: Ty, release: Callee,
        dict: Option<DictValue>, shared: bool, clear_only: bool) -> Callee
    {
        let drop = self.define(name, LLVMVoidTypeInContext(self.context), &mut [self.ptr()], true, false);
        if LLVMCountBasicBlocks(drop.function) == 0 {
            let original = LLVMGetInsertBlock(self.builder);
            let container = LLVMGetParam(drop.function, 0);
            let entry = self.block(drop, c"entry");
            let present = self.block(drop, c"present");
            let scan = self.block(drop, c"scan");
            let item = self.block(drop, c"item");
            let drained = self.block(drop, c"drained");
            let finish = self.block(drop, c"finish");
            let done = self.block(drop, c"done");
            self.at(entry);
            self.branch(self.icmp(Int::LLVMIntEQ, container, LLVMConstNull(self.ptr())), done, present);
            self.at(present);
            if shared {
                let owners = self.load(&Ty::Int, self.byte_offset(container, -8));
                self.branch(self.icmp(Int::LLVMIntEQ, owners, self.c_int(64, 1)), scan, finish);
            } else {
                self.go(scan);
            }
            self.at(scan);
            let previous = LLVMBuildPhi(self.builder, self.int(64), c"previous".as_ptr());
            let (row, more) = if let Some(kind) = dict {
                let name = if kind.string_key() {
                    c"pyr_native_strrecord_dict_next"
                } else {
                    c"pyr_native_record_dict_next"
                };
                let next = self.define(name, self.int(64), &mut [self.ptr(), self.int(64)], false, false);
                let row = self.call(next, &mut [container, previous]);
                (row, self.icmp(Int::LLVMIntSGE, row, self.c_int(64, 0)))
            } else {
                (previous, self.icmp(Int::LLVMIntULT, previous, self.list_len(container)))
            };
            self.branch(more, item, drained);
            self.at(item);
            let slot = if let Some(kind) = dict {
                self.record_dict_field(kind, self.dict_entries(container), row, true)
            } else {
                self.list_element(&ty, container, row)
            };
            self.call(release, &mut [self.load(&ty, slot)]);
            let next = if dict.is_some() { row } else {
                LLVMBuildAdd(self.builder, row, self.c_int(64, 1), c"next".as_ptr())
            };
            LLVMAddIncoming(previous, [self.c_int(64, if dict.is_some() { -1 } else { 0 }), next].as_mut_ptr(),
                [present, item].as_mut_ptr(), 2);
            self.go(scan);
            self.at(drained);
            if dict.is_none() {
                self.store(&Ty::Int, self.list_field(container, 1), self.c_int(64, 0));
            }
            self.go(finish);
            self.at(finish);
            if let Some(kind) = dict {
                self.release_record_dict_storage(kind, container, RecordListMode::Borrowed, shared);
            } else if !clear_only {
                self.list_ownership(if shared { c"pyr_native_list_release" } else { c"pyr_native_list_drop" },
                    container);
            }
            self.go(done);
            self.at(done);
            LLVMBuildRetVoid(self.builder);
            self.at(original);
        }
        drop
    }

    pub(super) unsafe fn record_field_address(
        &self,
        class: usize,
        record: LLVMValueRef,
        field: usize,
    ) -> LLVMValueRef {
        LLVMBuildStructGEP2(self.builder, self.records[class], record, field as u32, c"".as_ptr())
    }

    pub(super) unsafe fn release_nonfinal_record(&self, pointer: LLVMValueRef) {
        let function = self.define(c"pyr_native_release_nonfinal_record", LLVMVoidTypeInContext(self.context),
            &mut [self.ptr()], true, false);
        if LLVMCountBasicBlocks(function.function) == 0 {
            let original = LLVMGetInsertBlock(self.builder);
            let record = LLVMGetParam(function.function, 0);
            let entry = self.block(function, c"entry");
            let decrement = self.block(function, c"decrement");
            let done = self.block(function, c"done");
            self.at(entry);
            self.branch(self.icmp(Int::LLVMIntEQ, record, LLVMConstNull(self.ptr())), done, decrement);
            self.at(decrement);
            let header = self.byte_offset(record, -8);
            let owners = LLVMBuildLoad2(self.builder, self.int(64), header, c"owners".as_ptr());
            let remaining = LLVMBuildSub(self.builder, owners, self.c_int(64, 1), c"remaining".as_ptr());
            LLVMBuildStore(self.builder, remaining, header);
            self.go(done);
            self.at(done);
            LLVMBuildRetVoid(self.builder);
            self.at(original);
        }
        self.call(function, &mut [pointer]);
    }

    pub(super) unsafe fn status(&self, fault: Fault) -> LLVMValueRef {
        self.c_int(32, fault as i64)
    }

    pub(super) unsafe fn phi(
        &self,
        ty: LLVMTypeRef,
        mut values: Vec<LLVMValueRef>,
        mut blocks: Vec<LLVMBasicBlockRef>,
    ) -> LLVMValueRef {
        let phi = LLVMBuildPhi(self.builder, ty, c"".as_ptr());
        LLVMAddIncoming(
            phi,
            values.as_mut_ptr(),
            blocks.as_mut_ptr(),
            values.len() as u32,
        );
        phi
    }

    pub(super) unsafe fn binary(
        &self,
        op: Binary,
        ty: &Ty,
        a: LLVMValueRef,
        b: LLVMValueRef,
    ) -> LLVMValueRef {
        if *ty == Ty::Float {
            match op {
                Binary::Add => LLVMBuildFAdd(self.builder, a, b, c"".as_ptr()),
                Binary::Sub => LLVMBuildFSub(self.builder, a, b, c"".as_ptr()),
                Binary::Mul => LLVMBuildFMul(self.builder, a, b, c"".as_ptr()),
                comparison => {
                    let predicate = match comparison {
                        Binary::Eq => Real::LLVMRealOEQ,
                        Binary::Ne => Real::LLVMRealUNE,
                        Binary::Lt => Real::LLVMRealOLT,
                        Binary::Le => Real::LLVMRealOLE,
                        Binary::Gt => Real::LLVMRealOGT,
                        Binary::Ge => Real::LLVMRealOGE,
                        _ => unreachable!(),
                    };
                    LLVMBuildFCmp(self.builder, predicate, a, b, c"".as_ptr())
                }
            }
        } else {
            let predicate = match (op, ty) {
                (Binary::Eq, _) => Int::LLVMIntEQ,
                (Binary::Ne, _) => Int::LLVMIntNE,
                (Binary::Lt, Ty::Bool) => Int::LLVMIntULT,
                (Binary::Le, Ty::Bool) => Int::LLVMIntULE,
                (Binary::Gt, Ty::Bool) => Int::LLVMIntUGT,
                (Binary::Ge, Ty::Bool) => Int::LLVMIntUGE,
                (Binary::Lt, _) => Int::LLVMIntSLT,
                (Binary::Le, _) => Int::LLVMIntSLE,
                (Binary::Gt, _) => Int::LLVMIntSGT,
                (Binary::Ge, _) => Int::LLVMIntSGE,
                _ => unreachable!(),
            };
            self.icmp(predicate, a, b)
        }
    }

    pub(super) unsafe fn checked_integer(
        &self,
        name: &str,
        a: LLVMValueRef,
        b: LLVMValueRef,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let id = LLVMLookupIntrinsicID(name.as_ptr().cast(), name.len());
        assert_ne!(id, 0, "fixed LLVM intrinsic exists");
        let mut overload = [self.int(64)];
        let function = LLVMGetIntrinsicDeclaration(self.module, id, overload.as_mut_ptr(), 1);
        let signature = LLVMGlobalGetValueType(function);
        let result = self.call(
            Callee {
                function,
                signature,
            },
            &mut [a, b],
        );
        (
            self.extract(result, 0),
            self.choose(
                self.extract(result, 1),
                self.status(Fault::IntegerRange),
                self.c_int(32, 0),
            ),
        )
    }

    pub(super) unsafe fn floor(
        &self,
        target: Callee,
        a: LLVMValueRef,
        b: LLVMValueRef,
        modulo: bool,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let zero = self.block(target, c"div.zero");
        let check = self.block(target, c"div.check");
        let extreme = self.block(target, c"div.minimum");
        let ordinary = self.block(target, c"div.ok");
        let join = self.block(target, c"div.join");
        let int_zero = self.c_int(64, 0);
        self.branch(self.icmp(Int::LLVMIntEQ, b, int_zero), zero, check);
        self.at(zero);
        self.go(join);
        self.at(check);
        let min = self.icmp(Int::LLVMIntEQ, a, self.c_int(64, i64::MIN));
        let negative_one = self.icmp(Int::LLVMIntEQ, b, self.c_int(64, -1));
        self.branch(
            LLVMBuildAnd(self.builder, min, negative_one, c"".as_ptr()),
            extreme,
            ordinary,
        );
        self.at(extreme);
        self.go(join);
        self.at(ordinary);
        let remainder = LLVMBuildSRem(self.builder, a, b, c"".as_ptr());
        let different = self.icmp(
            Int::LLVMIntSLT,
            LLVMBuildXor(self.builder, remainder, b, c"".as_ptr()),
            int_zero,
        );
        let nonzero = self.icmp(Int::LLVMIntNE, remainder, int_zero);
        let adjust = LLVMBuildAnd(self.builder, different, nonzero, c"".as_ptr());
        let scalar = if modulo {
            self.choose(
                adjust,
                LLVMBuildAdd(self.builder, remainder, b, c"".as_ptr()),
                remainder,
            )
        } else {
            let quotient = LLVMBuildSDiv(self.builder, a, b, c"".as_ptr());
            self.choose(
                adjust,
                LLVMBuildSub(self.builder, quotient, self.c_int(64, 1), c"".as_ptr()),
                quotient,
            )
        };
        self.go(join);
        self.at(join);
        let good = self.c_int(32, 0);
        (
            self.phi(
                self.int(64),
                vec![int_zero, int_zero, scalar],
                vec![zero, extreme, ordinary],
            ),
            self.phi(
                self.int(32),
                vec![
                    self.status(Fault::ZeroDivision),
                    if modulo {
                        good
                    } else {
                        self.status(Fault::IntegerRange)
                    },
                    good,
                ],
                vec![zero, extreme, ordinary],
            ),
        )
    }

    pub(super) unsafe fn divide(
        &self,
        target: Callee,
        a: LLVMValueRef,
        b: LLVMValueRef,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let zero = self.block(target, c"fdiv.zero");
        let ordinary = self.block(target, c"fdiv.ok");
        let join = self.block(target, c"fdiv.join");
        let fzero = self.constant(Constant::Float(0.0));
        self.branch(
            LLVMBuildFCmp(self.builder, Real::LLVMRealOEQ, b, fzero, c"".as_ptr()),
            zero,
            ordinary,
        );
        self.at(zero);
        self.go(join);
        self.at(ordinary);
        let result = LLVMBuildFDiv(self.builder, a, b, c"".as_ptr());
        self.go(join);
        self.at(join);
        (
            self.phi(
                self.value_type(&Ty::Float),
                vec![fzero, result],
                vec![zero, ordinary],
            ),
            self.phi(
                self.int(32),
                vec![self.status(Fault::ZeroDivision), self.c_int(32, 0)],
                vec![zero, ordinary],
            ),
        )
    }

    pub(super) unsafe fn print(
        &self,
        ty: &Ty,
        value: LLVMValueRef,
    ) -> Result<(LLVMValueRef, LLVMValueRef), String> {
        let result = if *ty == Ty::Int {
            let printf = self.define(c"printf", self.int(32), &mut [self.ptr()], false, true);
            self.call(printf, &mut [self.global("%lld\n")?, value])
        } else {
            let puts = self.define(c"puts", self.int(32), &mut [self.ptr()], false, false);
            let text = if *ty == Ty::Bool {
                self.choose(value, self.global("True")?, self.global("False")?)
            } else {
                self.global("None")?
            };
            self.call(puts, &mut [text])
        };
        let failed = self.icmp(Int::LLVMIntSLT, result, self.c_int(32, 0));
        Ok((
            self.c_int(8, 0),
            self.choose(failed, self.status(Fault::Io), self.c_int(32, 0)),
        ))
    }

    pub(super) unsafe fn error_message_type(&self) -> LLVMTypeRef {
        self.aggregate(&mut [self.ptr(), self.int(64)])
    }

    pub(super) unsafe fn main_function(
        &self,
        entry: Callee,
        can_fail: bool,
        source_path: &str,
        origins: &[crate::SourceOrigin],
        string_errors: bool,
        list_errors: bool,
        dict_errors: bool,
        binding_errors: bool,
        explicit_faults: &[Fault],
        key_error_payload: bool,
        string_key_error: bool,
        explicit_error_message: bool,
        strdict_support: bool,
        strrecord_dict_support: bool,
    ) -> Result<(), String> {
        let main = self.define(c"main", self.int(32), &mut [], false, false);
        self.at(self.block(main, c"entry"));
        let key_slot = key_error_payload
            .then(|| LLVMBuildAlloca(self.builder, self.int(64), c"error.key".as_ptr()));
        let string_slot = string_key_error
            .then(|| LLVMBuildAlloca(self.builder, self.value_type(&Ty::Str), c"error.string.key".as_ptr()));
        let text_slot = explicit_error_message
            .then(|| LLVMBuildAlloca(self.builder, self.error_message_type(),
                c"error.message".as_ptr()));
        let mut args: Vec<_> = key_slot.into_iter().chain(string_slot).chain(text_slot).collect();
        let result = self.call(entry, &mut args);
        let zero = self.c_int(32, 0);
        if !can_fail {
            LLVMBuildRet(self.builder, zero);
            return Ok(());
        }
        let status = self.extract(result, 1);
        let line = self.extract(result, 2);
        let ok = self.block(main, c"success");
        let error = self.block(main, c"error");
        self.branch(self.icmp(Int::LLVMIntEQ, status, zero), ok, error);
        self.at(ok);
        LLVMBuildRet(self.builder, zero);
        self.at(error);
        let virtual_line = line;
        let mut line = line;
        let mut path = if origins.is_empty() { None } else { Some(self.global(source_path)?) };
        for origin in origins {
            let first = self.c_int(32, i64::from(origin.first_line));
            let in_module = self.icmp(Int::LLVMIntUGE, virtual_line, first);
            path = Some(self.choose(in_module, self.global(&origin.path)?, path.unwrap()));
            let local = LLVMBuildSub(self.builder, virtual_line,
                self.c_int(32, i64::from(origin.first_line - 1)), c"module.line".as_ptr());
            line = self.choose(in_module, local, line);
        }
        let error_path = || path.map_or_else(|| self.global(source_path), Ok);
        let fflush = self.define(c"fflush", self.int(32), &mut [self.ptr()], false, false);
        self.call(fflush, &mut [LLVMConstNull(self.ptr())]);
        if let Some(slot) = string_slot {
            let missing = self.block(main, c"missing.string.key");
            let other = self.block(main, c"other.error");
            self.branch(self.icmp(Int::LLVMIntEQ, status, self.status(Fault::StringKey)), missing, other);
            self.at(missing);
            let name = if self.reference_dicts {
                c"pyr_native_strrefdict_key_error"
            } else if strrecord_dict_support {
                c"pyr_native_strrecord_dict_key_error"
            } else {
                c"pyr_native_strdict_key_error"
            };
            let printer = self.define(name, LLVMVoidTypeInContext(self.context),
                &mut [self.ptr(), self.int(32), self.ptr()], false, false);
            let owner = if self.reference_lists {
                let ty = self.value_type(&Ty::Str);
                let owner_slot = LLVMBuildStructGEP2(self.builder, ty, slot,
                    strings::STRING_OWNER as u32, c"key.error.token".as_ptr());
                let token = LLVMBuildLoad2(self.builder, self.ptr(), owner_slot, c"".as_ptr());
                LLVMBuildStore(self.builder, LLVMConstNull(self.ptr()), owner_slot);
                let kind = LLVMBuildStructGEP2(self.builder, ty, slot, 2, c"key.error.kind".as_ptr());
                let bits = self.load(&Ty::Int, kind);
                self.store(&Ty::Int, kind,
                    LLVMBuildAnd(self.builder, bits, self.c_int(64, i64::MAX), c"".as_ptr()));
                Some(self.choose(self.icmp(Int::LLVMIntSLT, bits, self.c_int(64, 0)),
                    token, LLVMConstNull(self.ptr())))
            } else {
                None
            };
            self.call(printer, &mut [error_path()?, line, slot]);
            if let Some(owner) = owner {
                self.list_ownership(c"pyr_native_ref_owner_drop", owner);
            }
            LLVMBuildRet(self.builder, self.c_int(32, 1));
            self.at(other);
        }
        if let Some(slot) = key_slot {
            let key_error = self.block(main, c"missing.key");
            let ordinary_error = self.block(main, c"ordinary.error");
            self.branch(
                self.icmp(Int::LLVMIntEQ, status, self.status(Fault::Key)),
                key_error,
                ordinary_error,
            );
            self.at(key_error);
            let dprintf = self.define(
                c"dprintf",
                self.int(32),
                &mut [self.int(32), self.ptr()],
                false,
                true,
            );
            let key = LLVMBuildLoad2(self.builder, self.int(64), slot, c"key".as_ptr());
            self.call(
                dprintf,
                &mut [
                    self.c_int(32, 2),
                    self.global("%s:%u: KeyError: %lld\n")?,
                    error_path()?,
                    line,
                    key,
                ],
            );
            LLVMBuildRet(self.builder, self.c_int(32, 1));
            self.at(ordinary_error);
        }
        if let Some(slot) = text_slot {
            let tagged = self.block(main, c"explicit.error.message");
            let ordinary = self.block(main, c"unadorned.error");
            self.branch(self.icmp(Int::LLVMIntEQ, status, self.status(Fault::ValueMessage)), tagged, ordinary);
            self.at(tagged);
            let printer = self.define(c"pyr_native_report_value_error", LLVMVoidTypeInContext(self.context),
                &mut [self.ptr(), self.int(32), self.ptr()], false, false);
            self.call(printer, &mut [error_path()?, line, slot]);
            LLVMBuildRet(self.builder, self.c_int(32, 1));
            self.at(ordinary);
        }
        let mut error_name = self.global("NativeRuntimeError")?;
        if binding_errors || explicit_faults.contains(&Fault::CallBinding) {
            error_name = self.choose(
                self.icmp(Int::LLVMIntEQ, status, self.status(Fault::CallBinding)),
                self.global("TypeError")?,
                error_name,
            );
        }
        if strdict_support || strrecord_dict_support {
            error_name = self.choose(self.icmp(Int::LLVMIntEQ, status, self.status(Fault::HashSeed)),
                self.global("NativeHashSeedError")?, error_name);
        }
        for (fault, name) in [
            (Fault::IntegerRange, "NativeIntegerRange"),
            (Fault::Memory, "MemoryError"),
            (Fault::ZeroDivision, "ZeroDivisionError"),
            (Fault::InputFormat, "NativeInputFormat"),
            (Fault::Eof, "EOFError"),
            (Fault::Index, "IndexError"),
            (Fault::Bridge, "NativeBridgeError"),
            (Fault::Io, "NativeIOError"),
        ] {
            error_name = self.choose(
                self.icmp(Int::LLVMIntEQ, status, self.status(fault)),
                self.global(name)?,
                error_name,
            );
        }
        for (fault, name) in [
            (Fault::Overflow, "OverflowError"),
            (Fault::Value, "ValueError"),
            (Fault::StopIteration, "StopIteration"),
        ] {
            if explicit_faults.contains(&fault)
                || (fault != Fault::StopIteration && (string_errors || list_errors))
            {
                error_name = self.choose(
                    self.icmp(Int::LLVMIntEQ, status, self.status(fault)),
                    self.global(name)?,
                    error_name,
                );
            }
        }
        if explicit_faults.contains(&Fault::NoActiveException) {
            error_name = self.choose(
                self.icmp(Int::LLVMIntEQ, status, self.status(Fault::NoActiveException)),
                self.global("RuntimeError: No active exception to reraise")?,
                error_name,
            );
        }
        if list_errors {
            error_name = self.choose(
                self.icmp(Int::LLVMIntEQ, status, self.status(Fault::ListSize)),
                self.global("NativeListSizeLimit")?,
                error_name,
            );
        }
        if dict_errors {
            error_name = self.choose(
                self.icmp(Int::LLVMIntEQ, status, self.status(Fault::DictSize)),
                self.global("NativeDictSizeLimit")?,
                error_name,
            );
        }
        let dprintf = self.define(
            c"dprintf",
            self.int(32),
            &mut [self.int(32), self.ptr()],
            false,
            true,
        );
        self.call(
            dprintf,
            &mut [
                self.c_int(32, 2),
                self.global("%s:%u: %s\n")?,
                error_path()?,
                line,
                error_name,
            ],
        );
        LLVMBuildRet(self.builder, self.c_int(32, 1));
        Ok(())
    }

    pub(super) unsafe fn input(&self) -> Callee {
        let pair = self.aggregate(&mut [self.int(64), self.int(32)]);
        let function = self.define(c"pyr_read_i64", pair, &mut [], true, false);
        let getchar = self.define(c"getchar", self.int(32), &mut [], false, false);
        let start = self.block(function, c"entry");
        let eof = self.block(function, c"initial_eof");
        let sign = self.block(function, c"sign");
        let skip = self.block(function, c"skip_sign");
        let scan = self.block(function, c"scan");
        let digit = self.block(function, c"digit");
        let update = self.block(function, c"accumulate");
        let finish = self.block(function, c"finish");
        let format = self.block(function, c"invalid_format");
        self.at(start);
        let zero64 = self.c_int(64, 0);
        let zero1 = self.c_int(1, 0);
        let first = self.call(getchar, &mut []);
        let eof_code = self.c_int(32, -1);
        self.branch(self.icmp(Int::LLVMIntEQ, first, eof_code), eof, sign);
        self.at(eof);
        LLVMBuildRet(
            self.builder,
            self.pack(pair, &[zero64, self.status(Fault::Eof)]),
        );
        self.at(sign);
        let negative = self.icmp(Int::LLVMIntEQ, first, self.c_int(32, i64::from(b'-')));
        let plus = self.icmp(Int::LLVMIntEQ, first, self.c_int(32, i64::from(b'+')));
        self.branch(
            LLVMBuildOr(self.builder, negative, plus, c"".as_ptr()),
            skip,
            scan,
        );
        self.at(skip);
        let second = self.call(getchar, &mut []);
        self.go(scan);
        self.at(scan);
        let next_byte = self.phi(self.int(32), vec![first, second], vec![sign, skip]);
        let magnitude = self.phi(self.int(64), vec![zero64, zero64], vec![sign, skip]);
        let had_digits = self.phi(self.int(1), vec![zero1, zero1], vec![sign, skip]);
        let overflow = self.phi(self.int(1), vec![zero1, zero1], vec![sign, skip]);
        let newline = self.icmp(Int::LLVMIntEQ, next_byte, self.c_int(32, i64::from(b'\n')));
        let end = self.icmp(Int::LLVMIntEQ, next_byte, eof_code);
        self.branch(
            LLVMBuildOr(self.builder, newline, end, c"".as_ptr()),
            finish,
            digit,
        );
        self.at(digit);
        let numeric = LLVMBuildSub(
            self.builder,
            next_byte,
            self.c_int(32, i64::from(b'0')),
            c"".as_ptr(),
        );
        self.branch(
            self.icmp(Int::LLVMIntULE, numeric, self.c_int(32, 9)),
            update,
            format,
        );
        self.at(format);
        LLVMBuildRet(
            self.builder,
            self.pack(pair, &[zero64, self.status(Fault::InputFormat)]),
        );
        self.at(update);
        let wide = self.int(128);
        let base = LLVMBuildZExt(self.builder, magnitude, wide, c"".as_ptr());
        let numeric = LLVMBuildZExt(self.builder, numeric, wide, c"".as_ptr());
        let multiplied = LLVMBuildMul(self.builder, base, self.c_int(128, 10), c"".as_ptr());
        let sum = LLVMBuildAdd(self.builder, multiplied, numeric, c"".as_ptr());
        let limit = self.choose(
            negative,
            LLVMBuildZExt(self.builder, self.c_int(64, i64::MIN), wide, c"".as_ptr()),
            self.c_int(128, i64::MAX),
        );
        let too_large = LLVMBuildOr(
            self.builder,
            overflow,
            self.icmp(Int::LLVMIntUGT, sum, limit),
            c"".as_ptr(),
        );
        let stored = self.choose(
            too_large,
            magnitude,
            LLVMBuildTrunc(self.builder, sum, self.int(64), c"".as_ptr()),
        );
        let next = self.call(getchar, &mut []);
        LLVMAddIncoming(next_byte, &mut [next][0], &mut [update][0], 1);
        LLVMAddIncoming(magnitude, &mut [stored][0], &mut [update][0], 1);
        LLVMAddIncoming(had_digits, &mut [self.c_int(1, 1)][0], &mut [update][0], 1);
        LLVMAddIncoming(overflow, &mut [too_large][0], &mut [update][0], 1);
        self.go(scan);
        self.at(finish);
        let scalar = self.choose(
            negative,
            LLVMBuildNeg(self.builder, magnitude, c"".as_ptr()),
            magnitude,
        );
        let status = self.choose(
            had_digits,
            self.choose(
                overflow,
                self.status(Fault::IntegerRange),
                self.c_int(32, 0),
            ),
            self.status(Fault::InputFormat),
        );
        LLVMBuildRet(self.builder, self.pack(pair, &[scalar, status]));
        function
    }

    pub(super) unsafe fn bridge(&self, fixture: bool) -> Callee {
        let result = self.aggregate(&mut [self.int(64), self.int(32)]);
        let helper = self.define(
            if fixture { c"pyr_bridge_fixture" } else { c"pyr_bridge_roundtrip" },
            result,
            &mut [self.int(64), self.int(1)],
            true,
            false,
        );
        let status = self.int(32);
        let ptr = self.ptr();
        let open = self.define(c"pyr_v1_open", status, &mut [ptr], false, false);
        let box_i64 = self.define(
            c"pyr_v1_box_i64",
            status,
            &mut [ptr, self.int(64), ptr],
            false,
            false,
        );
        let unbox = self.define(
            c"pyr_v1_unbox_i64",
            status,
            &mut [ptr, ptr, ptr],
            false,
            false,
        );
        let release = self.define(c"pyr_v1_release", status, &mut [ptr, ptr], false, false);
        let close = self.define(c"pyr_v1_close", status, &mut [ptr], false, false);
        let collect = fixture.then(|| self.define(
            c"pyr_v1_test_collect",
            status,
            &mut [ptr, ptr],
            false,
            false,
        ));
        let start = self.block(helper, c"entry");
        let allocated = self.block(helper, c"opened");
        let rooted = self.block(helper, c"rooted");
        let read = self.block(helper, c"read");
        let drop_result = self.block(helper, c"release");
        let stale = fixture.then(|| self.block(helper, c"stale"));
        let finish = self.block(helper, c"close.success");
        let release_error = self.block(helper, c"cleanup.root");
        let close_error = self.block(helper, c"cleanup.context");
        let failure = self.block(helper, c"error");
        let done = self.block(helper, c"success");
        let zero = self.c_int(32, 0);
        self.at(start);
        let context = LLVMBuildAlloca(self.builder, ptr, c"context".as_ptr());
        LLVMBuildStore(self.builder, LLVMConstNull(ptr), context);
        let handle_ty = self.aggregate(&mut [self.int(64), self.int(64)]);
        let handle = LLVMBuildAlloca(self.builder, handle_ty, c"token".as_ptr());
        let out = LLVMBuildAlloca(self.builder, self.int(64), c"out".as_ptr());
        let opened = self.call(open, &mut [context]);
        self.branch(self.icmp(Int::LLVMIntEQ, opened, zero), allocated, failure);
        self.at(allocated);
        let ctx = LLVMBuildLoad2(self.builder, ptr, context, c"ctx".as_ptr());
        let did_box = self.call(
            box_i64,
            &mut [ctx, LLVMGetParam(helper.function, 0), handle],
        );
        self.branch(
            self.icmp(Int::LLVMIntEQ, did_box, zero),
            rooted,
            close_error,
        );
        self.at(rooted);
        if let Some(collect) = collect {
            let collected = self.call(collect, &mut [ctx, handle]);
            self.branch(self.icmp(Int::LLVMIntEQ, collected, zero), read, release_error);
        } else {
            self.go(read);
        }
        self.at(read);
        let did_read = self.call(unbox, &mut [ctx, handle, out]);
        self.branch(
            self.icmp(Int::LLVMIntEQ, did_read, zero),
            drop_result,
            release_error,
        );
        self.at(drop_result);
        let scalar = LLVMBuildLoad2(self.builder, self.int(64), out, c"result".as_ptr());
        let released = self.call(release, &mut [ctx, handle]);
        let dispatch = self.block(helper, c"released");
        self.branch(
            self.icmp(Int::LLVMIntEQ, released, zero),
            dispatch,
            close_error,
        );
        self.at(dispatch);
        if let Some(stale) = stale {
            self.branch(LLVMGetParam(helper.function, 1), stale, finish);
            self.at(stale);
            LLVMBuildStore(self.builder, self.c_int(64, 777), out);
            let rejected = self.call(unbox, &mut [ctx, handle, out]);
            let unchanged = self.icmp(
                Int::LLVMIntEQ,
                LLVMBuildLoad2(self.builder, self.int(64), out, c"sentinel".as_ptr()),
                self.c_int(64, 777),
            );
            let stale_status = self.icmp(Int::LLVMIntEQ, rejected, self.c_int(32, 3));
            let code = self.choose(
                LLVMBuildAnd(self.builder, unchanged, stale_status, c"".as_ptr()),
                self.status(Fault::Bridge),
                self.status(Fault::Io),
            );
            let closed = self.call(close, &mut [context]);
            LLVMBuildRet(
                self.builder,
                self.pack(
                    result,
                    &[
                        self.c_int(64, 0),
                        self.choose(self.icmp(Int::LLVMIntEQ, closed, zero), code, self.status(Fault::Io)),
                    ],
                ),
            );
        } else {
            self.go(finish);
        }
        self.at(finish);
        let closed = self.call(close, &mut [context]);
        self.branch(self.icmp(Int::LLVMIntEQ, closed, zero), done, failure);
        self.at(done);
        LLVMBuildRet(self.builder, self.pack(result, &[scalar, zero]));
        self.at(release_error);
        self.call(release, &mut [ctx, handle]);
        self.go(close_error);
        self.at(close_error);
        self.call(close, &mut [context]);
        self.go(failure);
        self.at(failure);
        LLVMBuildRet(
            self.builder,
            self.pack(result, &[self.c_int(64, 0), self.status(Fault::Bridge)]),
        );
        helper
    }
}

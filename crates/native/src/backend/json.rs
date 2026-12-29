use super::*;

impl Module {
    pub(super) unsafe fn json_scalar(&self) -> LLVMTypeRef {
        self.aggregate(&mut [self.int(32), self.int(64)])
    }

    unsafe fn json_schema(&self, fields: &[(&str, &Ty)], records: &[crate::hir::Record],
                          constructor_order: bool) -> LLVMValueRef {
        let field_type = self.aggregate(&mut [self.ptr(), self.int(64), self.int(32),
            self.int(32), self.json_scalar(), self.ptr(), self.int(64)]);
        let mut entries = fields.iter().map(|&(name, ty)| {
            let base = ty.optional_payload().unwrap_or(ty);
            let address = self.immutable_bytes_global(c"json.field.name", name.as_bytes(), 1);
            let child = match ty {
                Ty::Record(class) => Some((*class, 2)),
                Ty::List(ListElement::Record(class)) => Some((*class, 5)),
                _ => None,
            };
            let (kind, children, count) = if let Some((class, kind)) = child {
                let record = &records[class];
                let fields = if constructor_order {
                    record.json_fields().expect("verified child JSON schema")
                } else {
                    record.fields.iter().map(|(name, ty)| (name.as_str(), ty)).collect()
                };
                (kind, self.json_schema(&fields, records, constructor_order), fields.len())
            } else {
                let kind = match base {
                    Ty::Int => 0,
                    Ty::Bool => 1,
                    Ty::Float => 3,
                    Ty::Str => 4,
                    _ => unreachable!("verified JSON scalar field"),
                };
                (kind, LLVMConstNull(self.ptr()), 0)
            };
            LLVMConstNamedStruct(field_type, [
                address, self.c_int(64, name.len() as i64),
                self.c_int(32, kind),
                self.c_int(32, i64::from(ty.optional_payload().is_some())),
                LLVMConstNull(self.json_scalar()), children, self.c_int(64, count as i64),
            ].as_mut_ptr(), 7)
        }).collect::<Vec<_>>();
        let array = LLVMArrayType2(field_type, entries.len() as u64);
        let schema = LLVMAddGlobal(self.module, array, c"json.schema".as_ptr());
        LLVMSetLinkage(schema, LLVMLinkage::LLVMPrivateLinkage);
        LLVMSetGlobalConstant(schema, 1);
        LLVMSetInitializer(schema, LLVMConstArray2(field_type, entries.as_mut_ptr(), entries.len() as u64));
        schema
    }

    unsafe fn json_layout_schema(&self, class: usize, records: &[crate::hir::Record]) -> LLVMValueRef {
        let field_type = self.aggregate(&mut [self.ptr(), self.int(64), self.int(32), self.int(32),
            self.int(64), self.int(64), self.ptr(), self.int(64)]);
        let mut entries = records[class].fields.iter().enumerate().map(|(index, (name, ty))| {
            let base = ty.optional_payload().unwrap_or(ty);
            let child = match base {
                Ty::Record(child) => Some((*child, 2)),
                Ty::List(ListElement::Record(child)) => Some((*child, 5)),
                _ => None,
            };
            let (kind, schema, count) = if let Some((child, kind)) = child {
                (kind, self.json_layout_schema(child, records), records[child].fields.len())
            } else {
                let kind = match base {
                    Ty::Int => 0,
                    Ty::Bool => 1,
                    Ty::Float => 3,
                    Ty::Str => 4,
                    Ty::List(ListElement::Int) => 6,
                    Ty::List(ListElement::Bool) => 7,
                    _ => unreachable!("verified JSON layout field"),
                };
                (kind, LLVMConstNull(self.ptr()), 0)
            };
            let offset = LLVMOffsetOfElement(self.data, self.records[class], index as u32);
            let nullable = ty.optional_payload().is_some();
            let payload = if nullable { LLVMOffsetOfElement(self.data, self.value_type(ty), 1) } else { 0 };
            // Service layout labels are immutable, including their JSON escaping.
            // The standalone JSON writer still consumes the original field names.
            let encoded;
            let label = if self.encoded_json_layout_keys {
                let mut prefix = Vec::new();
                if index != 0 {
                    prefix.push(b',');
                }
                serde_json::to_writer(&mut prefix, name).expect("write an immutable JSON label to a Vec");
                prefix.push(b':');
                encoded = prefix;
                encoded.as_slice()
            } else {
                name.as_bytes()
            };
            LLVMConstNamedStruct(field_type, [
                self.immutable_bytes_global(c"json.layout.name", label, 1),
                self.c_int(64, label.len() as i64), self.c_int(32, kind), self.c_int(32, i64::from(nullable)),
                self.c_int(64, offset as i64), self.c_int(64, payload as i64),
                schema, self.c_int(64, count as i64),
            ].as_mut_ptr(), 8)
        }).collect::<Vec<_>>();
        let array = LLVMArrayType2(field_type, entries.len() as u64);
        let schema = LLVMAddGlobal(self.module, array, c"json.layout".as_ptr());
        LLVMSetLinkage(schema, LLVMLinkage::LLVMPrivateLinkage);
        LLVMSetGlobalConstant(schema, 1);
        LLVMSetInitializer(schema, LLVMConstArray2(field_type, entries.as_mut_ptr(), entries.len() as u64));
        schema
    }
}

impl FunctionEmitter<'_> {
    pub(super) unsafe fn checked_json_record_args(&self, input: LLVMValueRef, class: usize, window: Option<LLVMValueRef>)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let records = self.plan.records();
        let fields = records[class].json_fields().expect("verified JSON schema");
        let shape = crate::hir::json_shape(records, class).expect("verified JSON leaves");
        let types = shape.transport_types();
        let schema = llvm.json_schema(&fields, records, true);
        let scalar = llvm.json_scalar();
        let out = self.json_scalar_out;
        let mut params = vec![llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.int(64), llvm.int(64)];
        let mut args = vec![out, llvm.extract(input, 0), llvm.extract(input, 1),
            schema, llvm.c_int(64, fields.len() as i64), llvm.c_int(64, types.len() as i64)];
        let name = if let Some(window) = window {
            params.push(llvm.int(64));
            args.push(window);
            c"pyr_native_json_bind_window"
        } else {
            c"pyr_native_json_bind_record"
        };
        let binder = llvm.define(name, llvm.int(32), &mut params, false, false);
        let status = llvm.call(binder, &mut args);
        let args = shape.leaf_types().iter().enumerate().map(|(index, ty)| {
            let mut index = llvm.c_int(64, index as i64);
            let slot = LLVMBuildGEP2(llvm.builder, scalar, out, &mut index, 1, c"json.value.slot".as_ptr());
            let pair = LLVMBuildLoad2(llvm.builder, scalar, slot, c"json.scalar".as_ptr());
            let number = llvm.extract(pair, 1);
            let base = ty.optional_payload().unwrap_or(ty);
            if *base == Ty::Str || matches!(base, Ty::List(ListElement::Record(_))) {
                return number;
            }
            let value = match base {
                Ty::Bool => llvm.icmp(Int::LLVMIntNE, number, llvm.c_int(64, 0)),
                Ty::Float => LLVMBuildBitCast(llvm.builder, number, llvm.value_type(base),
                    c"json.float".as_ptr()),
                _ => number,
            };
            if ty.optional_payload().is_some() {
                let present = llvm.icmp(Int::LLVMIntEQ, llvm.extract(pair, 0), llvm.c_int(32, 2));
                let tag = LLVMBuildZExt(llvm.builder, present, llvm.int(8), c"json.optional.present".as_ptr());
                llvm.pack(llvm.value_type(ty), &[tag, value])
            } else {
                value
            }
        }).collect::<Vec<_>>();
        (llvm.pack(llvm.value_type(&Ty::Tuple(types)), &args), status)
    }

    pub(super) unsafe fn checked_json_array_next(&self, input: LLVMValueRef, range: LLVMValueRef, cursor: LLVMValueRef)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let next = llvm.define(c"pyr_native_json_array_next", llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false);
        let status = llvm.call(next, &mut [self.json_array_out, llvm.extract(input, 0), llvm.extract(input, 1),
            range, cursor]);
        (llvm.load(&Ty::Tuple(vec![Ty::Int, Ty::Int]), self.json_array_out), status)
    }

    pub(super) unsafe fn checked_json_string(&self, input: LLVMValueRef, range: LLVMValueRef,
                                            nullable: bool) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let materialize = llvm.define(c"pyr_native_json_materialize_string", llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(32)], false, false);
        let status = llvm.call(materialize, &mut [self.string_out, llvm.extract(input, 0),
            llvm.extract(input, 1), range, llvm.c_int(32, i64::from(nullable))]);
        let value = llvm.load(&Ty::Str, self.string_out);
        let value = if nullable {
            let ty = Ty::Optional(Box::new(Ty::Str));
            let present = llvm.icmp(Int::LLVMIntNE, range, llvm.c_int(64, 0));
            llvm.choose(present, llvm.pack_optional(&ty, value), LLVMConstNull(llvm.value_type(&ty)))
        } else {
            value
        };
        (value, status)
    }

    pub(super) unsafe fn checked_json_record_encode(&self, input: LLVMValueRef, class: usize)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let record = &self.plan.records()[class];
        let shape = crate::hir::json_output_shape(self.plan.records(), class).expect("verified JSON encoder shape");
        if shape.requires_layout() {
            let schema = llvm.json_layout_schema(class, self.plan.records());
            let name = if llvm.service_json { c"pyr_native_service_json_write_layout" } else { c"pyr_native_json_write_layout" };
            let writer = llvm.define(name, llvm.int(32),
                &mut [llvm.ptr(), llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.ptr()], false, false);
            let direct = if shape.contains_string() {
                llvm.define(c"pyr_native_string_direct_view", LLVMVoidTypeInContext(llvm.context),
                    &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false).function
            } else {
                LLVMConstNull(llvm.ptr())
            };
            let status = llvm.call(writer, &mut [self.bytes_out, input, schema,
                llvm.c_int(64, record.fields.len() as i64), direct]);
            return (llvm.load(&Ty::Bytes, self.bytes_out), status);
        }
        let fields = record.fields.iter().map(|(name, ty)| (name.as_str(), ty)).collect::<Vec<_>>();
        let schema = llvm.json_schema(&fields, self.plan.records(), false);
        let mut count = 0;
        self.write_json_leaves(class, input, &mut count);
        let name = if llvm.service_json { c"pyr_native_service_json_write_record" } else { c"pyr_native_json_write_record" };
        let writer = llvm.define(name, llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.ptr()], false, false);
        let strings = if self.json_string_out.is_null() { LLVMConstNull(llvm.ptr()) } else { self.json_string_out };
        let status = llvm.call(writer, &mut [self.bytes_out, schema, self.json_scalar_out,
            llvm.c_int(64, fields.len() as i64), llvm.c_int(64, count), strings]);
        (llvm.load(&Ty::Bytes, self.bytes_out), status)
    }

    pub(super) unsafe fn checked_json_list_encode(&self, input: LLVMValueRef, class: usize)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let records = self.plan.records();
        let schema = llvm.json_layout_schema(class, records);
        let direct = if crate::hir::json_output_shape(records, class).expect("verified list item").contains_string() {
            llvm.define(c"pyr_native_string_direct_view", LLVMVoidTypeInContext(llvm.context),
                &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false).function
        } else {
            LLVMConstNull(llvm.ptr())
        };
        let writer = llvm.define(c"pyr_native_json_write_record_list", llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.ptr()], false, false);
        let status = llvm.call(writer, &mut [self.bytes_out, input, schema,
            llvm.c_int(64, records[class].fields.len() as i64), direct]);
        (llvm.load(&Ty::Bytes, self.bytes_out), status)
    }

    pub(super) unsafe fn checked_json_string_encode(&self, value: LLVMValueRef)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let [data, length, kind, auxiliary] = llvm.string_fields(value);
        let direct = llvm.define(c"pyr_native_string_direct_view", LLVMVoidTypeInContext(llvm.context),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false);
        let writer = llvm.define(c"pyr_native_json_write_string", llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64), llvm.ptr()], false, false);
        let status = llvm.call(writer, &mut [self.bytes_out, data, length, kind, auxiliary, direct.function]);
        (llvm.load(&Ty::Bytes, self.bytes_out), status)
    }

    unsafe fn write_json_leaves(&self, class: usize, input: LLVMValueRef, count: &mut i64) {
        let llvm = self.llvm;
        let scalar = llvm.json_scalar();
        for (field, (_, ty)) in self.plan.records()[class].fields.iter().enumerate() {
            let address = llvm.record_field_address(class, input, field);
            let value = llvm.load(ty, address);
            if let Ty::Record(child) = ty {
                self.write_json_leaves(*child, value, count);
                continue;
            }
            let (payload, present) = match ty.optional_payload() {
                Some(_) => (llvm.extract(value, 1),
                    llvm.icmp(Int::LLVMIntNE, llvm.extract(value, 0), llvm.c_int(8, 0))),
                None => (value, llvm.c_int(1, 1)),
            };
            let base = ty.optional_payload().unwrap_or(ty);
            let mut index = llvm.c_int(64, *count);
            let number = match base {
                Ty::Bool => LLVMBuildZExt(llvm.builder, payload, llvm.int(64), c"json.boolean.payload".as_ptr()),
                Ty::Float => LLVMBuildBitCast(llvm.builder, payload, llvm.int(64), c"json.float.payload".as_ptr()),
                Ty::Str => {
                    let slot = LLVMBuildGEP2(llvm.builder, llvm.value_type(&Ty::Str), self.json_string_out,
                        &mut index, 1, c"json.string.slot".as_ptr());
                    let [data, length, kind, auxiliary] = llvm.string_fields(payload);
                    let direct = llvm.define(c"pyr_native_string_direct_view", LLVMVoidTypeInContext(llvm.context),
                        &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false);
                    llvm.call(direct, &mut [slot, data, length, kind, auxiliary]);
                    index
                }
                _ => payload,
            };
            let presence = llvm.choose(present, llvm.c_int(32, 2), llvm.c_int(32, 1));
            let number = llvm.choose(present, number, llvm.c_int(64, 0));
            let value = llvm.pack(scalar, &[presence, number]);
            *count += 1;
            let slot = LLVMBuildGEP2(llvm.builder, scalar, self.json_scalar_out, &mut index, 1,
                c"json.value.slot".as_ptr());
            LLVMBuildStore(llvm.builder, value, slot);
        }
    }
}

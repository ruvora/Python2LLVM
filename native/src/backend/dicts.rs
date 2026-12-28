//! Native dictionary operations and the caller-provided error-key slot.
use super::*;
use crate::mir::{memory::FixedKey, string::StringLiteral};
use crate::DictValue;

impl Module {
    pub(super) unsafe fn record_dict_field(&self, kind: DictValue, entries: LLVMValueRef,
                                mut row: LLVMValueRef, value: bool) -> LLVMValueRef {
        let (entry_type, field) = if kind.string_key() {
            (self.aggregate(&mut [self.ptr(), self.int(64), self.ptr(), self.ptr()]), 3)
        } else {
            (self.aggregate(&mut [self.int(64), self.ptr()]), u32::from(value))
        };
        let entry = LLVMBuildGEP2(self.builder, entry_type, entries, &mut row, 1, c"record.entry".as_ptr());
        LLVMBuildStructGEP2(self.builder, entry_type, entry, field, c"".as_ptr())
    }

    unsafe fn strdict_value_field(
        &self,
        entries: LLVMValueRef,
        row: LLVMValueRef,
    ) -> LLVMValueRef {
        self.strdict_row_field(entries, row, 3)
    }

    unsafe fn strdict_row_field(
        &self,
        entries: LLVMValueRef,
        mut row: LLVMValueRef,
        field: u32,
    ) -> LLVMValueRef {
        let entry_type = self.aggregate(&mut [self.ptr(), self.int(64), self.ptr(), self.int(64)]);
        let entry = LLVMBuildGEP2(
            self.builder,
            entry_type,
            entries,
            &mut row,
            1,
            c"string.entry".as_ptr(),
        );
        LLVMBuildStructGEP2(self.builder, entry_type, entry, field, c"".as_ptr())
    }
    pub(super) unsafe fn dict_layout(&self) -> LLVMTypeRef {
        self.aggregate(&mut [
            self.ptr(),
            self.ptr(),
            self.ptr(),
            self.int(64),
            self.int(64),
            self.int(64),
            self.int(64),
            self.int(64),
        ])
    }

    unsafe fn dict_field(&self, dict: LLVMValueRef, field: u32) -> LLVMValueRef {
        LLVMBuildStructGEP2(self.builder, self.dict_layout(), dict, field, c"".as_ptr())
    }

    pub(super) unsafe fn dict_len(&self, dict: LLVMValueRef) -> LLVMValueRef {
        self.load(&Ty::Int, self.dict_field(dict, 3))
    }

    pub(super) unsafe fn dict_entries(&self, dict: LLVMValueRef) -> LLVMValueRef {
        LLVMBuildLoad2(
            self.builder,
            self.ptr(),
            self.dict_field(dict, 1),
            c"entries".as_ptr(),
        )
    }

    unsafe fn row_field(
        &self,
        entries: LLVMValueRef,
        mut row: LLVMValueRef,
        field: u32,
    ) -> LLVMValueRef {
        let pair = self.aggregate(&mut [self.int(64), self.int(64)]);
        let entry = LLVMBuildGEP2(self.builder, pair, entries, &mut row, 1, c"entry".as_ptr());
        LLVMBuildStructGEP2(self.builder, pair, entry, field, c"".as_ptr())
    }

    unsafe fn dict_entry(&self, dict: LLVMValueRef, row: LLVMValueRef, field: u32) -> LLVMValueRef {
        self.row_field(self.dict_entries(dict), row, field)
    }

    unsafe fn fixed_record_slot(&self, dict: LLVMValueRef, row: usize) -> LLVMValueRef {
        LLVMBuildGEP2(self.builder, self.ptr(), self.dict_entries(dict),
            &mut self.c_int(64, row as i64), 1, c"fixed.record".as_ptr())
    }

    unsafe fn dict_payload(&self, ty: &Ty, field: LLVMValueRef) -> LLVMValueRef {
        let bits = self.load(&Ty::Int, field);
        if *ty == Ty::Float {
            LLVMBuildBitCast(self.builder, bits, self.value_type(ty), c"".as_ptr())
        } else {
            bits
        }
    }

    unsafe fn dict_bits(&self, value: LLVMValueRef) -> LLVMValueRef {
        LLVMBuildBitCast(self.builder, value, self.int(64), c"".as_ptr())
    }

    unsafe fn dict_lookup_row(&self, dict: LLVMValueRef, key: LLVMValueRef, record: bool) -> LLVMValueRef {
        let lookup = self.define(
            if record { c"pyr_native_record_dict_find" } else { c"pyr_native_dict_find" },
            self.int(64),
            &mut [self.ptr(), self.int(64)],
            false,
            false,
        );
        self.call(lookup, &mut [dict, key])
    }

    pub(super) unsafe fn dict_ownership(&self, name: &CStr, pointer: LLVMValueRef) {
        let operation = self.define(
            name,
            LLVMVoidTypeInContext(self.context),
            &mut [self.ptr()],
            false,
            false,
        );
        self.call(operation, &mut [pointer]);
    }
}

impl FunctionEmitter<'_> {
    fn string_dictionary(&self, id: ValueId) -> bool {
        matches!(self.function.values[id.0], Ty::Dict(item) if item.string_key())
    }

    fn reference_dictionary(&self, id: ValueId) -> bool {
        matches!(self.function.values[id.0], Ty::Dict(item) if item.reference_value())
    }

    fn record_dictionary(&self, id: ValueId) -> Option<DictValue> {
        match self.function.values[id.0] {
            Ty::Dict(item) if item.pointer_value() => Some(item),
            _ => None,
        }
    }

    fn static_dict_string(&self, id: ValueId) -> bool {
        self.function.memory.static_dict_keys.contains(&id) || self.static_list_inputs.contains(&id)
    }

    unsafe fn reference_value_move(&self, block: BlockId) -> LLVMValueRef {
        self.function.memory.moved_dict_strings.get(&block)
            .map_or_else(|| LLVMConstNull(self.llvm.ptr()), |&owner| {
                if let OwnerSlot::Returned(slice) = owner
                    && let Some((&concat, _)) = self.function.strings.concat_windows.iter()
                        .find(|(_, window)| window.slice == slice)
                {
                    // Fusion publishes the detached allocation at concat. The
                    // forwarded slice leaves its own cleanup slot empty.
                    self.owners[&OwnerSlot::Returned(concat)]
                } else {
                    self.owners[&owner]
                }
            })
    }

    pub(super) unsafe fn string_error_pointer(&self) -> LLVMValueRef {
        assert!(self.function.string_key_error);
        let offset = self.function.params.len()
            + usize::from(self.function.memory.result == ReturnAbi::CallerSlot)
            + usize::from(self.function.key_error_payload);
        LLVMGetParam(self.target.function, offset as u32)
    }

    pub(super) unsafe fn string_error_pointer_for(&self, block: BlockId) -> LLVMValueRef {
        if let Some(handler) = self.function.failure_targets.get(&block) {
            return self.caught_string_keys[handler];
        }
        self.string_error_pointer()
    }
    pub(super) unsafe fn preserved_error_owner(&self, status: LLVMValueRef) -> LLVMValueRef {
        if !self.function.string_key_error {
            return null_mut();
        }
        let llvm = self.llvm;
        let from = LLVMGetInsertBlock(llvm.builder);
        let key = llvm.block(self.target, c"key.error.owner");
        let done = llvm.block(self.target, c"key.error.cleanup");
        llvm.branch(
            llvm.icmp(Int::LLVMIntEQ, status, llvm.status(Fault::StringKey)),
            key,
            done,
        );
        llvm.at(key);
        let view = LLVMBuildLoad2(
                llvm.builder,
                llvm.value_type(&Ty::Str),
                self.string_error_pointer(),
                c"error.key".as_ptr(),
            );
        let owner = llvm.extract(view, strings::STRING_OWNER);
        let owner = if llvm.reference_lists {
            let transferred = llvm.icmp(Int::LLVMIntSLT, llvm.extract(view, 2), llvm.c_int(64, 0));
            llvm.choose(transferred, LLVMConstNull(llvm.ptr()), owner)
        } else {
            owner
        };
        llvm.go(done);
        llvm.at(done);
        llvm.phi(
            llvm.ptr(),
            vec![LLVMConstNull(llvm.ptr()), owner],
            vec![from, key],
        )
    }

    pub(super) unsafe fn mark_error_owner(&self, claimed: LLVMValueRef) {
        let llvm = self.llvm;
        let update = llvm.block(self.target, c"key.error.claim");
        let done = llvm.block(self.target, c"key.error.claimed");
        llvm.branch(claimed, update, done);
        llvm.at(update);
        let kind = LLVMBuildStructGEP2(llvm.builder, llvm.value_type(&Ty::Str),
            self.string_error_pointer(), 2, c"key.error.kind".as_ptr());
        let bits = llvm.load(&Ty::Int, kind);
        llvm.store(&Ty::Int, kind,
            LLVMBuildOr(llvm.builder, bits, llvm.c_int(64, i64::MIN), c"".as_ptr()));
        llvm.go(done);
        llvm.at(done);
    }

    unsafe fn strdict_key_view(&self, key: ValueId) -> LLVMValueRef {
        let Some(FixedKey::String(bytes)) = self.function.memory.dict_constant_keys.get(&key)
        else {
            return self.values[key.0];
        };
        if !matches!(self.string_repr(key), Representation::Fixed(_)) {
            return self.values[key.0];
        }
        // A fixed-width literal has a verified Unicode value and static storage.
        // This use can read compile-time UTF-8 bytes through the ordinary key ABI.
        self.llvm.string_literal(&StringLiteral {
            length: std::str::from_utf8(bytes)
                .expect("verified string key")
                .chars()
                .count(),
            bytes: bytes.clone(),
            representation: Representation::Utf8,
            offsets: Vec::new(),
        })
    }

    unsafe fn strdict_lookup(&self, dict: ValueId, key: ValueId) -> LLVMValueRef {
        let llvm = self.llvm;
        let reference = self.reference_dictionary(dict);
        let record = self.record_dictionary(dict).is_some();
        if (reference || record) && let Some(site) = self.function.memory.fixed_dict_views.get(&dict)
            && let [FixedKey::String(bytes)] = self.function.memory.fixed_dicts[site].as_slice()
        {
            if let Some(constant) = self.function.memory.dict_constant_keys.get(&key) {
                return llvm.c_int(64, if *constant == self.function.memory.fixed_dicts[site][0] { 0 } else { -1 });
            }
            let text = std::str::from_utf8(bytes).expect("verified fixed string key");
            let repr = if bytes.is_ascii() { Representation::Ascii } else { Representation::Utf8 };
            let literal = llvm.string_literal(&StringLiteral {
                length: text.chars().count(), bytes: bytes.clone(), representation: repr, offsets: Vec::new(),
            });
            let query = self.values[key.0];
            let length = llvm.extract(query, 1);
            let size_matches = llvm.icmp(Int::LLVMIntEQ, length, llvm.extract(literal, 1));
            let origin = LLVMGetInsertBlock(llvm.builder);
            let compare = llvm.block(self.target, c"fixed.key.compare");
            let done = llvm.block(self.target, c"fixed.key.done");
            llvm.branch(size_matches, compare, done);
            llvm.at(compare);
            let found = llvm.string_compare(Binary::Eq, query, literal, self.string_repr(key), repr);
            let compared = LLVMGetInsertBlock(llvm.builder);
            llvm.go(done);
            llvm.at(done);
            let found = llvm.phi(llvm.int(1), vec![llvm.c_int(1, 0), found], vec![origin, compared]);
            return llvm.choose(found, llvm.c_int(64, 0), llvm.c_int(64, -1));
        }
        let static_key = if reference {
            self.static_dict_string(key)
        } else if record {
            self.function.memory.static_dict_keys.contains(&key)
                && !self.function.strings.short_record_hash_keys.contains(&key)
        } else {
            self.function.memory.static_dict_keys.contains(&key) && !matches!(
                self.function.memory.dict_constant_keys.get(&key),
                Some(FixedKey::String(bytes)) if bytes.len() < 64
            )
        };
        let static_window = reference && static_key &&
            self.function.strings.literal_window_offsets.keys().any(|slice| {
                matches!(&self.function.blocks[slice.0].end, Some(Term::Try { success, .. })
                    if self.function.blocks[success.0].params[0] == key)
            });
        if record && static_key {
            llvm.strrecord_dict_hash_memo.set(true);
        }
        let name = match (record, reference, static_key, static_window) {
            (true, _, true, _) => c"pyr_native_strrecord_dict_find_static_parts",
            (true, _, false, _) => c"pyr_native_strrecord_dict_find_parts",
            (false, true, true, true) => c"pyr_native_strrefdict_find_static_window",
            (false, true, true, false) => c"pyr_native_strrefdict_find_static_parts",
            (false, true, false, _) => c"pyr_native_strrefdict_find_parts",
            (false, false, true, _) => c"pyr_native_strdict_find_static_parts",
            (false, false, false, _) => c"pyr_native_strdict_find_parts",
        };
        let borrowed_nested = self.function.memory.borrowed_nested_dicts.values().any(|&value| value == dict);
        let ascii_singleton = ((self.function.memory.reference_dict_inputs.contains(&dict) && static_key)
            || (borrowed_nested && self.function.memory.static_dict_keys.contains(&key)))
            && !static_window && self.string_repr(key) == Representation::Ascii;
        let static_field_key = self.function.memory.borrowed_field_keys.iter().any(|(&lookup, &(source, ..))| {
            self.function.memory.static_field_keys.contains(&source)
                && matches!(self.function.blocks[lookup.0].end, Some(Term::Try {
                    operation: Fallible::DictRead(receiver, input), ..
                }) if receiver == dict && input == key)
        });
        let key = self.strdict_key_view(key);
        let find = llvm.define(
            name,
            llvm.int(64),
            &mut [
                llvm.ptr(),
                llvm.ptr(),
                llvm.int(64),
                llvm.int(64),
                llvm.int(64),
            ],
            false,
            false,
        );
        if !static_window {
            // Only the static-window lookup itself can publish a memo entry.
            // LLVM 19 encodes a Ref effect as 01 for argument, inaccessible, and other memory.
            let memory = LLVMGetEnumAttributeKindForName(c"memory".as_ptr(), 6);
            LLVMAddAttributeAtIndex(
                find.function,
                u32::MAX,
                LLVMCreateEnumAttribute(llvm.context, memory, 0b01_01_01),
            );
        }
        for attribute in [c"willreturn", c"nounwind"] {
            let kind =
                LLVMGetEnumAttributeKindForName(attribute.as_ptr(), attribute.to_bytes().len());
            LLVMAddAttributeAtIndex(
                find.function,
                u32::MAX,
                LLVMCreateEnumAttribute(llvm.context, kind, 0),
            );
        }
        let table = self.values[dict.0];
        let fields = llvm.string_fields(key);
        let fallback = || llvm.call(find, &mut [table, fields[0], fields[1], fields[2], fields[3]]);
        if static_field_key {
            return self.lookup_small_ascii_table(table, fields, fallback);
        }
        if !ascii_singleton {
            return fallback();
        }
        let singleton = llvm.block(self.target, c"ascii.singleton");
        let runtime = llvm.block(self.target, c"string.table.lookup");
        let miss = llvm.block(self.target, c"ascii.singleton.miss");
        let ascii = llvm.block(self.target, c"ascii.singleton.bytes");
        let compare = llvm.block(self.target, c"ascii.singleton.compare");
        let done = llvm.block(self.target, c"ascii.singleton.done");
        let one = llvm.c_int(64, 1);
        let zero = llvm.c_int(64, 0);
        let used = llvm.load(&Ty::Int, llvm.dict_field(table, 4));
        let single_live = LLVMBuildAnd(llvm.builder, llvm.icmp(Int::LLVMIntEQ, used, one),
            llvm.icmp(Int::LLVMIntEQ, llvm.dict_len(table), one), c"single.live".as_ptr());
        llvm.branch(single_live, singleton, runtime);
        llvm.at(singleton);
        let entries = llvm.dict_entries(table);
        let extent = llvm.load(&Ty::Int, llvm.row_field(entries, zero, 1));
        let width = LLVMBuildAnd(llvm.builder, extent, llvm.c_int(64, 7), c"stored.width".as_ptr());
        let count = LLVMBuildLShr(llvm.builder, extent, llvm.c_int(64, 3), c"stored.units".as_ptr());
        let simple = llvm.block(self.target, c"ascii.singleton.width");
        llvm.branch(llvm.icmp(Int::LLVMIntULE, width, one), simple, runtime);
        llvm.at(simple);
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, count, fields[1]), ascii, miss);
        llvm.at(ascii);
        // A matching byte sequence is ASCII by the proof on the query.
        // An empty match needs no dereference.
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, count, zero), done, compare);
        llvm.at(compare);
        let bytes = LLVMBuildLoad2(llvm.builder, llvm.ptr(), entries, c"stored.bytes".as_ptr());
        let cmp = llvm.define(c"memcmp", llvm.int(32), &mut [llvm.ptr(), llvm.ptr(), llvm.int(64)],
            false, false);
        let equal = llvm.icmp(Int::LLVMIntEQ, llvm.call(cmp, &mut [bytes, fields[0], count]), llvm.c_int(32, 0));
        let absent = llvm.c_int(64, -1);
        let compared = llvm.choose(equal, zero, absent);
        llvm.go(done);
        llvm.at(miss);
        llvm.go(done);
        llvm.at(runtime);
        let row = fallback();
        llvm.go(done);
        llvm.at(done);
        llvm.phi(llvm.int(64), vec![zero, compared, absent, row], vec![ascii, compare, miss, runtime])
    }

    unsafe fn lookup_small_ascii_table(&self, table: LLVMValueRef, key: [LLVMValueRef; 4],
        fallback: impl FnOnce() -> LLVMValueRef) -> LLVMValueRef
    {
        let llvm = self.llvm;
        let word = llvm.int(64);
        let zero = llvm.c_int(64, 0);
        let end = llvm.block(self.target, c"field.key.lookup.done");
        let slow = llvm.block(self.target, c"field.key.lookup.hash");
        let absent = llvm.block(self.target, c"field.key.lookup.absent");
        let first = llvm.block(self.target, c"field.key.lookup.first");
        let second = llvm.block(self.target, c"field.key.lookup.second");
        let next = llvm.block(self.target, c"field.key.lookup.next");
        let used = llvm.load(&Ty::Int, llvm.dict_field(table, 4));
        let mut eligible = llvm.icmp(Int::LLVMIntEQ, used, llvm.dict_len(table));
        for predicate in [
            llvm.icmp(Int::LLVMIntUGT, used, zero),
            llvm.icmp(Int::LLVMIntULE, used, llvm.c_int(64, 2)),
            llvm.icmp(Int::LLVMIntEQ, key[2], llvm.c_int(64, 9)),
        ] {
            eligible = LLVMBuildAnd(llvm.builder, eligible, predicate, c"".as_ptr());
        }
        llvm.branch(eligible, first, slow);
        let mut values = Vec::new();
        let mut blocks = Vec::new();
        let compare = llvm.define(c"memcmp", llvm.int(32), &mut [llvm.ptr(), llvm.ptr(), word], false, false);
        for (row, start, miss) in [(0, first, next), (1, second, absent)] {
            llvm.at(start);
            let entries = llvm.dict_entries(table);
            let index = llvm.c_int(64, row);
            let extent = llvm.load(&Ty::Int, llvm.strdict_row_field(entries, index, 1));
            let width = LLVMBuildAnd(llvm.builder, extent, llvm.c_int(64, 7), c"".as_ptr());
            let bytes = LLVMBuildLShr(llvm.builder, extent, llvm.c_int(64, 3), c"".as_ptr());
            let length = llvm.block(self.target, c"field.key.lookup.length");
            let nonempty = llvm.block(self.target, c"field.key.lookup.nonempty");
            let same = llvm.block(self.target, c"field.key.lookup.compare");
            let hit = llvm.block(self.target, c"field.key.lookup.hit");
            // Wide native keys may denote the same ASCII characters. Leave
            // them to the representation-independent table lookup.
            llvm.branch(llvm.icmp(Int::LLVMIntULE, width, llvm.c_int(64, 1)), length, slow);
            llvm.at(length);
            llvm.branch(llvm.icmp(Int::LLVMIntEQ, bytes, key[1]), nonempty, miss);
            llvm.at(nonempty);
            llvm.branch(llvm.icmp(Int::LLVMIntEQ, bytes, zero), hit, same);
            llvm.at(same);
            let stored = LLVMBuildLoad2(llvm.builder, llvm.ptr(), llvm.strdict_row_field(entries, index, 0), c"".as_ptr());
            let cmp = llvm.call(compare, &mut [stored, key[0], bytes]);
            llvm.branch(llvm.icmp(Int::LLVMIntEQ, cmp, llvm.c_int(32, 0)), hit, miss);
            llvm.at(hit);
            llvm.go(end);
            values.push(index);
            blocks.push(hit);
        }
        llvm.at(next);
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, used, llvm.c_int(64, 2)), second, absent);
        llvm.at(absent);
        llvm.go(end);
        values.push(llvm.c_int(64, -1));
        blocks.push(absent);
        llvm.at(slow);
        values.push(fallback());
        blocks.push(slow);
        llvm.go(end);
        llvm.at(end);
        llvm.phi(word, values, blocks)
    }

    unsafe fn dictionary_lookup(&self, dict: ValueId, key: ValueId) -> LLVMValueRef {
        if self.string_dictionary(dict) {
            return self.strdict_lookup(dict, key);
        }
        let llvm = self.llvm;
        let record = self.record_dictionary(dict).is_some();
        if record && let Some(site) = self.function.memory.fixed_dict_views.get(&dict)
            && let [FixedKey::Int(stored)] = self.function.memory.fixed_dicts[site].as_slice()
        {
            let matches = llvm.icmp(Int::LLVMIntEQ, self.values[key.0], llvm.c_int(64, *stored));
            return llvm.choose(matches, llvm.c_int(64, 0), llvm.c_int(64, -1));
        }
        llvm.dict_lookup_row(self.values[dict.0], self.values[key.0], record)
    }

    unsafe fn strdict_set(
        &self,
        dict: LLVMValueRef,
        key: ValueId,
        item: ValueId,
        move_slot: LLVMValueRef,
        record_write: Option<(BlockId, usize, DictValue)>,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        let record = record_write.is_some();
        LLVMBuildStore(llvm.builder, self.strdict_key_view(key), self.strdict_key);
        let mut parameters = vec![llvm.ptr(), llvm.ptr(),
            if record { llvm.ptr() } else { llvm.int(64) }, llvm.int(64), llvm.ptr()];
        if record {
            parameters.extend([llvm.int(32), llvm.ptr()]);
        }
        let compound = record_write.and_then(|(_, _, kind)| self.compound_dict_release(kind));
        if compound.is_some() {
            parameters.truncate(5);
            parameters.push(llvm.ptr());
        }
        let set = llvm.define(
            if compound.is_some() { c"pyr_native_strrecord_dict_set_take" }
            else if record { c"pyr_native_strrecord_dict_set" } else { c"pyr_native_strdict_set" },
            llvm.int(32),
            &mut parameters,
            false,
            false,
        );
        // Native strdict_support.h distinguishes program-static data from an
        // ordinary borrow of the table, which is never memoized.
        let stable = if self.function.memory.static_dict_keys.contains(&key) {
            if record && self.function.strings.short_record_hash_keys.contains(&key) {
                1 // Program-lifetime storage without requesting hash memoization.
            } else {
                if record {
                    llvm.strrecord_dict_hash_memo.set(true);
                }
                2
            }
        } else {
            0
        };
        let move_slot = if llvm.reference_lists && LLVMIsNull(move_slot) == 0 {
            let owner = llvm.extract(self.values[key.0], strings::STRING_OWNER);
            let bits = LLVMBuildPtrToInt(llvm.builder, owner, llvm.int(64), c"".as_ptr());
            let tag = LLVMBuildAnd(llvm.builder, bits, llvm.c_int(64, 1), c"".as_ptr());
            let shared = llvm.icmp(Int::LLVMIntNE, tag, llvm.c_int(64, 0));
            llvm.choose(shared, LLVMConstNull(llvm.ptr()), move_slot)
        } else {
            move_slot
        };
        let mut args = vec![dict, self.strdict_key,
            if record { self.values[item.0] } else { llvm.dict_bits(self.values[item.0]) },
            llvm.c_int(64, stable), move_slot];
        if let Some(release) = compound {
            args.push(self.removed_record);
            let status = llvm.call(set, &mut args);
            self.release_removed_record(release);
            return status;
        }
        if let Some((block, index, kind)) = record_write {
            args.extend(self.record_dict_write_args(block, index, kind));
        }
        llvm.call(set, &mut args)
    }

    unsafe fn strrefdict_set(
        &self,
        dict: LLVMValueRef,
        key: ValueId,
        item: ValueId,
        key_move: LLVMValueRef,
        value_move: LLVMValueRef,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        LLVMBuildStore(llvm.builder, self.strdict_key_view(key), self.strdict_key);
        LLVMBuildStore(llvm.builder, self.values[item.0], self.strrefdict_value);
        let set = llvm.define(
            c"pyr_native_strrefdict_set",
            llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.ptr(), llvm.ptr()],
            false,
            false,
        );
        llvm.call(set, &mut [
            dict, self.strdict_key, self.strrefdict_value,
            llvm.c_int(64, if self.static_dict_string(key) { 2 } else { 0 }),
            llvm.c_int(64, i64::from(self.static_dict_string(item))),
            key_move, value_move,
        ])
    }

    unsafe fn dict_new_with_checked_fill(
        &self,
        block: BlockId,
        pairs: &[(ValueId, ValueId)],
        shared: bool,
        kind: DictValue,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let reference = kind.reference_value();
        let record = kind.pointer_value();
        let mut coalesced = Vec::new();
        let constants = &self.function.memory.dict_constant_keys;
        let pairs = if reference && pairs.len() > 1 && pairs.iter().all(|&(key, item)| {
            constants.contains_key(&key) && self.static_dict_string(item)
        }) {
            // The expressions have already run. Immortal values require no
            // retention, so publish only the final value for each first key.
            for &(key, item) in pairs {
                if let Some((_, previous)) = coalesced.iter_mut()
                    .find(|(first, _)| constants[first] == constants[&key])
                {
                    *previous = item;
                } else {
                    coalesced.push((key, item));
                }
            }
            &coalesced
        } else {
            pairs
        };
        let new = llvm.define(
            if record {
                Self::record_dictionary_symbol(kind, c"pyr_native_record_dict_new", c"pyr_native_strrecord_dict_new")
            } else if reference { c"pyr_native_strrefdict_new" } else { c"pyr_native_strdict_new" },
            llvm.int(32),
            &mut [llvm.ptr(), llvm.int(64), llvm.int(64)],
            false,
            false,
        );
        let status = llvm.call(
            new,
            &mut [
                self.dict_result,
                llvm.c_int(64, pairs.len() as i64),
                llvm.c_int(64, i64::from(shared)),
            ],
        );
        let dict = LLVMBuildLoad2(llvm.builder, llvm.ptr(), self.dict_result, c"dict".as_ptr());
        if pairs.is_empty() {
            return (dict, status);
        }
        let failed = llvm.block(self.target, c"literal.failed");
        let done = llvm.block(self.target, c"literal.created");
        let mut origin = LLVMGetInsertBlock(llvm.builder);
        let mut previous = status;
        let zero = llvm.c_int(32, 0);
        let mut values = Vec::with_capacity(pairs.len() + 1);
        let mut blocks = Vec::with_capacity(pairs.len() + 1);
        for (index, &(key, item)) in pairs.iter().enumerate() {
            let fill = llvm.block(self.target, c"literal.fill");
            values.push(previous);
            blocks.push(origin);
            llvm.checked_branch(llvm.icmp(Int::LLVMIntEQ, previous, zero), fill, failed);
            llvm.at(fill);
            let no_move = LLVMConstNull(llvm.ptr());
            previous = if reference {
                self.strrefdict_set(dict, key, item, no_move, no_move)
            } else if record && !kind.string_key() {
                self.int_record_dict_set(dict, key, item, block, index, kind)
            } else {
                self.strdict_set(dict, key, item, no_move, record.then_some((block, index, kind)))
            };
            origin = fill;
        }
        values.push(previous);
        blocks.push(origin);
        llvm.checked_branch(llvm.icmp(Int::LLVMIntEQ, previous, zero), done, failed);
        llvm.at(failed);
        let error = llvm.phi(llvm.int(32), values, blocks);
        let shared = self
            .function
            .memory
            .shared_slots
            .contains(&OwnerSlot::Returned(block));
        if record {
            self.release_record_dict(kind, dict, shared);
        } else {
            llvm.dict_ownership(match (reference, shared) {
                (true, true) => c"pyr_native_strrefdict_release",
                (true, false) => c"pyr_native_strrefdict_drop",
                (false, true) => c"pyr_native_strdict_release",
                (false, false) => c"pyr_native_strdict_drop",
            }, dict);
        }
        llvm.go(done);
        llvm.at(done);
        let outcome = llvm.phi(llvm.int(32), vec![zero, error], vec![origin, failed]);
        (dict, outcome)
    }

    pub(super) fn record_dictionary_symbol(kind: DictValue, integer: &'static CStr,
                                           string: &'static CStr) -> &'static CStr {
        if kind.string_key() { string } else { integer }
    }

    unsafe fn compound_dict_release(&self, kind: DictValue) -> Option<Callee> {
        if matches!(kind, DictValue::StrRecordList(_)) {
            return Some(self.llvm.descriptor_release(&kind.ty(), self.record_field_releases));
        }
        let class = kind.record_class()?;
        self.record_field_releases.get(&class).copied()
    }

    unsafe fn release_removed_record(&self, release: Callee) {
        let llvm = self.llvm;
        let removed = LLVMBuildLoad2(llvm.builder, llvm.ptr(), self.removed_record, c"removed.record".as_ptr());
        llvm.call(release, &mut [removed]);
    }

    pub(super) unsafe fn release_record_dict(&self, kind: DictValue, dict: LLVMValueRef, shared: bool) {
        if matches!(kind, DictValue::StrRecordList(_)) {
            let release = self.llvm.descriptor_release(&Ty::Dict(kind), self.record_field_releases);
            self.llvm.call(release, &mut [dict]);
            return;
        }
        if let Some(release) = self.compound_dict_release(kind) {
            self.llvm.release_compound_container(dict, kind.record_class().unwrap(), release, Some(kind), shared, false);
            return;
        }
        let mode = self.function.memory.record_dict_mode(kind).expect("verified dictionary mode");
        self.llvm.release_record_dict_storage(kind, dict, mode, shared);
    }

    unsafe fn record_dict_mode(&self, kind: DictValue) -> LLVMValueRef {
        self.llvm.c_int(32, self.function.memory.record_dict_mode(kind).expect("verified dictionary mode") as i64)
    }

    unsafe fn record_dict_write_args(&self, block: BlockId, index: usize, kind: DictValue) -> [LLVMValueRef; 2] {
        let memory = &self.function.memory;
        let move_owner = match memory.record_dict_mode(kind).expect("verified dictionary mode") {
            RecordListMode::Owned => Some(&memory.record_slot_moves[&block][index]),
            RecordListMode::Shared => memory.shared_record_dict_moves.get(&block),
            RecordListMode::Borrowed => None,
        };
        [self.record_dict_mode(kind),
         move_owner.map_or_else(|| LLVMConstNull(self.llvm.ptr()), |owner| self.owners[owner])]
    }

    unsafe fn int_record_dict_set(&self, dict: LLVMValueRef, key: ValueId, item: ValueId,
                                  block: BlockId, index: usize, kind: DictValue) -> LLVMValueRef {
        let llvm = self.llvm;
        if let Some(release) = self.compound_dict_release(kind) {
            let set = llvm.define(c"pyr_native_record_dict_set_take", llvm.int(32),
                &mut [llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.ptr()], false, false);
            let status = llvm.call(set, &mut [dict, self.values[key.0], self.values[item.0], self.removed_record]);
            self.release_removed_record(release);
            return status;
        }
        let set = llvm.define(c"pyr_native_record_dict_set", llvm.int(32),
            &mut [llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.int(32), llvm.ptr()], false, false);
        let [mode, move_slot] = self.record_dict_write_args(block, index, kind);
        llvm.call(set, &mut [dict, self.values[key.0], self.values[item.0], mode, move_slot])
    }

    unsafe fn record_dict_read_row(&self, block: BlockId, kind: DictValue, entries: LLVMValueRef,
                                   row: LLVMValueRef) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let place = llvm.record_dict_field(kind, entries, row, true);
        let record = llvm.load(&kind.ty(), place);
        let zero = llvm.c_int(32, 0);
        if !self.function.memory.owner_slots.contains(&OwnerSlot::Returned(block)) {
            return (record, zero);
        }
        let count_ptr = llvm.byte_offset(record, -8);
        let count = llvm.load(&Ty::Int, count_ptr);
        let origin = LLVMGetInsertBlock(llvm.builder);
        let acquire = llvm.block(self.target, c"record.acquire");
        let done = llvm.block(self.target, c"record.acquired");
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, count, llvm.c_int(64, -1)), done, acquire);
        llvm.at(acquire);
        let incremented = LLVMBuildAdd(llvm.builder, count, llvm.c_int(64, 1), c"".as_ptr());
        llvm.store(&Ty::Int, count_ptr, incremented);
        llvm.go(done);
        llvm.at(done);
        let status = llvm.phi(llvm.int(32), vec![llvm.status(Fault::DictSize), zero], vec![origin, acquire]);
        (record, status)
    }

    pub(super) unsafe fn error_key_pointer(&self, block: BlockId) -> LLVMValueRef {
        assert!(self.function.key_error_payload);
        if let Some(handler) = self.function.failure_targets.get(&block) {
            return self.caught_integer_keys[handler];
        }
        let index = self.function.params.len()
            + usize::from(self.function.memory.result == ReturnAbi::CallerSlot);
        LLVMGetParam(self.target.function, index as u32)
    }

    unsafe fn write_string_key_error(&self, block: BlockId, key: ValueId) {
        let llvm = self.llvm;
        let view = if let Some(&(source, parent, field)) = self.function.memory.borrowed_field_keys.get(&block)
            && !self.function.memory.static_field_keys.contains(&source)
        {
            let key = self.values[key.0];
            let original = llvm.load(&Ty::Str, self.string_field_address(parent, field));
            let token = |value| llvm.extract(value, strings::STRING_OWNER);
            let null = LLVMConstNull(llvm.ptr());
            let borrow = LLVMBuildAnd(llvm.builder, llvm.icmp(Int::LLVMIntEQ, token(key), null),
                llvm.icmp(Int::LLVMIntNE, token(original), null), c"".as_ptr());
            let origin = LLVMGetInsertBlock(llvm.builder);
            let capture = llvm.block(self.target, c"field.key.error.capture");
            let done = llvm.block(self.target, c"field.key.error.ready");
            llvm.branch(borrow, capture, done);
            llvm.at(capture);
            // No mutation is possible between preflight and this miss. The
            // root can grant the error slot its own token without allocating.
            self.acquire_string_field(original, false, llvm.c_int(1, 0));
            let owned = llvm.load(&Ty::Str, self.string_out);
            let flag = LLVMBuildOr(llvm.builder, llvm.extract(owned, 2), llvm.c_int(64, i64::MIN), c"".as_ptr());
            let claimed = LLVMBuildInsertValue(llvm.builder, owned, flag, 2, c"error.key.transferred".as_ptr());
            llvm.go(done);
            llvm.at(done);
            llvm.phi(llvm.value_type(&Ty::Str), vec![key, claimed], vec![origin, capture])
        } else if let Some(&(list, index)) = self.function.memory.borrowed_record_dict_keys.get(&block)
            && let Some(owned) = self.move_list_key_to_error(list, index)
        {
            // The error slot now owns the element token. Any other owner of
            // the same shared root must still be cleaned up.
            let claimed = LLVMBuildOr(llvm.builder, llvm.extract(owned, 2),
                llvm.c_int(64, i64::MIN), c"".as_ptr());
            LLVMBuildInsertValue(llvm.builder, owned, claimed, 2, c"error.key.transferred".as_ptr())
        } else {
            self.values[key.0]
        };
        LLVMBuildStore(llvm.builder, view, self.string_error_pointer_for(block));
    }

    pub(super) unsafe fn prepare_dicts(&mut self) {
        let llvm = self.llvm;
        if self.function.values.iter().any(|ty| matches!(ty, Ty::Dict(kind)
            if self.compound_dict_release(*kind).is_some()))
        {
            self.removed_record = LLVMBuildAlloca(llvm.builder, llvm.ptr(), c"removed.record.slot".as_ptr());
        }
        for &read in self.function.memory.dict_update_reads.values() {
            self.dict_read_slots.entry(read).or_insert_with(|| {
                LLVMBuildAlloca(llvm.builder, llvm.ptr(), c"dict.read.slot".as_ptr())
            });
        }
        if self
            .function
            .values
            .iter()
            .any(|ty| matches!(ty, Ty::Dict(item) if item.string_key()))
        {
            self.strdict_key = LLVMBuildAlloca(
                llvm.builder,
                llvm.value_type(&Ty::Str),
                c"key.temporary".as_ptr(),
            );
        }
        if self.function.values.iter().any(|ty| matches!(ty, Ty::Dict(item) if item.reference_value())) {
            self.strrefdict_value = LLVMBuildAlloca(
                llvm.builder, llvm.value_type(&Ty::Str), c"dict.string.value".as_ptr(),
            );
        }
        for (&site, rows) in &self.function.memory.fixed_dicts {
            let dict = LLVMBuildAlloca(llvm.builder, llvm.dict_layout(), c"fixed.dict".as_ptr());
            let Term::Try { operation: Fallible::DictNew(kind, _), .. } =
                self.function.blocks[site.0].end.as_ref().unwrap() else {
                    unreachable!("verified dictionary creation");
                };
            let slot_type = if kind.reference_value() {
                llvm.value_type(&Ty::Str)
            } else if kind.record_class().is_some() {
                llvm.ptr()
            } else {
                llvm.aggregate(&mut [llvm.int(64), llvm.int(64)])
            };
            let entries = LLVMBuildArrayAlloca(
                llvm.builder,
                slot_type,
                llvm.c_int(64, rows.len() as i64),
                c"fixed.entries".as_ptr(),
            );
            LLVMBuildStore(llvm.builder, entries, llvm.dict_field(dict, 1));
            llvm.store(
                &Ty::Int,
                llvm.dict_field(dict, 3),
                llvm.c_int(64, rows.len() as i64),
            );
            self.fixed_dicts.insert(site, dict);
        }
        if self.function.memory.dict_owners.iter().any(|owner| matches!(owner, OwnerSlot::Returned(id)
            if matches!(self.function.blocks[id.0].end, Some(Term::Try { operation: Fallible::DictNew(..), .. }))))
        {
            self.dict_result = LLVMBuildAlloca(self.llvm.builder, self.llvm.ptr(), c"dict.result".as_ptr());
        }
    }

    unsafe fn next_dict_row(&self, dict: ValueId, previous: ValueId) -> LLVMValueRef {
        let llvm = self.llvm;
        let symbol = if let Some(kind) = self.record_dictionary(dict) {
            Self::record_dictionary_symbol(kind, c"pyr_native_record_dict_next", c"pyr_native_strrecord_dict_next")
        } else if self.reference_dictionary(dict) {
            c"pyr_native_strrefdict_next"
        } else if self.string_dictionary(dict) {
            c"pyr_native_strdict_next"
        } else {
            c"pyr_native_dict_next"
        };
        let next = llvm.define(symbol, llvm.int(64), &mut [llvm.ptr(), llvm.int(64)], false, false);
        llvm.call(next, &mut [self.values[dict.0], self.values[previous.0]])
    }

    pub(super) unsafe fn dict_operation(&self, id: ValueId, op: &Op, ty: &Ty) -> LLVMValueRef {
        let llvm = self.llvm;
        let value = |id: ValueId| self.values[id.0];
        match op {
            Op::DictLength(dict) => llvm.dict_len(value(*dict)),
            Op::DictContains(dict, key, invert) => {
                if self.function.memory.fixed_dict_row(*dict, *key).is_some() {
                    return llvm.c_int(1, i64::from(!invert));
                }
                let row = self.dictionary_lookup(*dict, *key);
                let predicate = if *invert {
                    Int::LLVMIntSLT
                } else {
                    Int::LLVMIntSGE
                };
                llvm.icmp(predicate, row, llvm.c_int(64, 0))
            }
            Op::DictScan(dict) => {
                if let Some(&rows) = self.function.memory.dense_record_dict_scans.get(&id) {
                    return llvm.pack(llvm.value_type(ty), &[llvm.c_int(64, rows as i64), llvm.c_int(1, 1)]);
                }
                let dict = value(*dict);
                let limit = llvm.load(&Ty::Int, llvm.dict_field(dict, 4));
                let dense = llvm.icmp(Int::LLVMIntEQ, limit, llvm.dict_len(dict));
                llvm.pack(llvm.value_type(ty), &[limit, dense])
            }
            Op::DictIteratorNext(dict, previous) => self.next_dict_row(*dict, *previous),
            Op::DictNext(dict, previous, scan) => {
                let scan = value(*scan);
                let dense = llvm.block(self.target, c"dense.scan");
                let sparse = llvm.block(self.target, c"sparse.scan");
                let done = llvm.block(self.target, c"dict.scan");
                llvm.branch(llvm.extract(scan, 1), dense, sparse);
                llvm.at(dense);
                let row = LLVMBuildAdd(
                    llvm.builder,
                    value(*previous),
                    llvm.c_int(64, 1),
                    c"row".as_ptr(),
                );
                let in_bounds = llvm.icmp(Int::LLVMIntULT, row, llvm.extract(scan, 0));
                let contiguous = llvm.choose(in_bounds, row, llvm.c_int(64, -1));
                llvm.go(done);
                llvm.at(sparse);
                let indirect = self.next_dict_row(*dict, *previous);
                llvm.go(done);
                llvm.at(done);
                llvm.phi(
                    llvm.int(64),
                    vec![contiguous, indirect],
                    vec![dense, sparse],
                )
            }
            Op::DictHasEntry(_, row) => llvm.icmp(Int::LLVMIntSGE, value(*row), llvm.c_int(64, 0)),
            Op::DictKeyAt(dict, row, _) => {
                let entries = self.dict_scan_rows[row];
                let field = if let Some(kind) = self.record_dictionary(*dict) {
                    llvm.record_dict_field(kind, entries, value(*row), false)
                } else {
                    llvm.row_field(entries, value(*row), 0)
                };
                llvm.load(&Ty::Int, field)
            }
            Op::DictReadPresent(dict, row, _) => {
                let entries = self.dict_scan_rows[row];
                let field = if self.string_dictionary(*dict) {
                    llvm.strdict_value_field(entries, value(*row))
                } else {
                    llvm.row_field(entries, value(*row), 1)
                };
                llvm.dict_payload(ty, field)
            }
            Op::DictWritePresent(dict, row, item, _) => {
                let entries = self.dict_scan_rows[row];
                let field = if self.string_dictionary(*dict) {
                    llvm.strdict_value_field(entries, value(*row))
                } else {
                    llvm.row_field(entries, value(*row), 1)
                };
                llvm.store(&Ty::Int, field, llvm.dict_bits(value(*item)));
                llvm.c_int(8, 0)
            }
            _ => unreachable!("verified dictionary operation"),
        }
    }

    unsafe fn read_reference_dict_row(
        &self,
        block: BlockId,
        dict: LLVMValueRef,
        row: LLVMValueRef,
        scanned_entries: Option<LLVMValueRef>,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let borrowed = self.function.memory.borrowed_dict_strings.contains(&block);
        if borrowed || llvm.packed_dict_values {
            let view = llvm.value_type(&Ty::Str);
            let entries = scanned_entries.unwrap_or_else(|| llvm.dict_entries(dict));
            if llvm.packed_dict_values {
                let int = llvm.int(64);
                let body = LLVMBuildLoad2(llvm.builder, llvm.ptr(),
                    self.packed_dict_field(entries, row, 3), c"packed.value.body".as_ptr());
                let shape = LLVMBuildLoad2(llvm.builder, int,
                    self.packed_dict_field(entries, row, 5), c"packed.value.shape".as_ptr());
                let shift = |bits| LLVMBuildLShr(llvm.builder, shape, llvm.c_int(64, bits), c"".as_ptr());
                let mask = |arg, bits: u32| {
                    LLVMBuildAnd(llvm.builder, arg, llvm.c_int(64, (1i64 << bits) - 1i64), c"".as_ptr())
                };
                let mut decoded = LLVMConstNull(view);
                for (index, part) in [body, mask(shift(5), 29), mask(shape, 5), shift(34)]
                    .into_iter().enumerate()
                {
                    decoded = LLVMBuildInsertValue(llvm.builder, decoded, part, index as u32, c"packed.value".as_ptr());
                }
                let zero = llvm.c_int(32, 0);
                if borrowed || (scanned_entries.is_some() && self.plan.static_dict_values()) {
                    return (decoded, zero);
                }
                let owner = LLVMBuildLoad2(llvm.builder, llvm.ptr(),
                    self.packed_dict_field(entries, row, 4), c"packed.value.owner".as_ptr());
                let original = LLVMGetInsertBlock(llvm.builder);
                let acquire = llvm.block(self.target, c"value.acquire");
                let done = llvm.block(self.target, c"value.acquired");
                llvm.branch(llvm.icmp(Int::LLVMIntEQ, owner, LLVMConstNull(llvm.ptr())), done, acquire);
                llvm.at(acquire);
                let (hold, status) = self.capture_reference_dict_value(dict, row);
                llvm.go(done);
                llvm.at(done);
                return (llvm.phi(view, vec![decoded, hold], vec![original, acquire]),
                    llvm.phi(llvm.int(32), vec![zero, status], vec![original, acquire]));
            }
            let entry = llvm.aggregate(&mut [llvm.ptr(), llvm.int(64), llvm.ptr(), view]);
            let mut indices = [row, llvm.c_int(32, 3)];
            let slot = LLVMBuildGEP2(llvm.builder, entry, entries,
                indices.as_mut_ptr(), 2, c"borrowed.value.slot".as_ptr());
            let data = llvm.load(&Ty::Str, slot);
            return (LLVMBuildInsertValue(llvm.builder, data, LLVMConstNull(llvm.ptr()),
                strings::STRING_OWNER as u32, c"borrowed.value".as_ptr()), llvm.c_int(32, 0));
        }
        self.capture_reference_dict_value(dict, row)
    }

    unsafe fn capture_reference_dict_value(&self, dict: LLVMValueRef, row: LLVMValueRef)
        -> (LLVMValueRef, LLVMValueRef)
    {
        let llvm = self.llvm;
        let capture = llvm.define(
            c"pyr_native_strrefdict_value",
            llvm.int(32),
            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64)],
            false,
            false,
        );
        let status = llvm.call(capture, &mut [self.strrefdict_value, dict, row, llvm.c_int(64, 0)]);
        (llvm.load(&Ty::Str, self.strrefdict_value), status)
    }

    unsafe fn packed_dict_field(
        &self, entries: LLVMValueRef, row: LLVMValueRef, field: i64,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        let int = llvm.int(64);
        let entry = llvm.aggregate(&mut [llvm.ptr(), int, llvm.ptr(), llvm.ptr(), llvm.ptr(), int]);
        LLVMBuildGEP2(llvm.builder, entry, entries, [row, llvm.c_int(32, field)].as_mut_ptr(),
            2, c"packed.value.field".as_ptr())
    }

    unsafe fn replace_packed_static(
        &self, entries: LLVMValueRef, row: LLVMValueRef, value: LLVMValueRef,
    ) {
        let llvm = self.llvm;
        let data = llvm.extract(value, 0);
        let shape = self.packed_dict_shape(value);
        LLVMBuildStore(llvm.builder, data, self.packed_dict_field(entries, row, 3));
        LLVMBuildStore(llvm.builder, shape, self.packed_dict_field(entries, row, 5));
        if self.plan.static_dict_values() {
            return;
        }
        let owner = self.packed_dict_field(entries, row, 4);
        let previous = LLVMBuildLoad2(llvm.builder, llvm.ptr(), owner, c"previous.value.owner".as_ptr());
        let null = LLVMConstNull(llvm.ptr());
        LLVMBuildStore(llvm.builder, null, owner);
        let drop = llvm.block(self.target, c"previous.value.drop");
        let done = llvm.block(self.target, c"packed.value.replaced");
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, previous, null), done, drop);
        llvm.at(drop);
        llvm.list_ownership(c"pyr_native_ref_owner_drop", previous);
        llvm.go(done);
        llvm.at(done);
    }

    unsafe fn packed_dict_shape(&self, view: LLVMValueRef) -> LLVMValueRef {
        let llvm = self.llvm;
        let [_, length, kind, auxiliary] = llvm.string_fields(view);
        let length = LLVMBuildShl(llvm.builder, length, llvm.c_int(64, 5), c"".as_ptr());
        let auxiliary = LLVMBuildShl(llvm.builder, auxiliary, llvm.c_int(64, 34), c"".as_ptr());
        let extent = LLVMBuildOr(llvm.builder, length, auxiliary, c"".as_ptr());
        LLVMBuildOr(llvm.builder, kind, extent, c"packed.value.shape".as_ptr())
    }

    fn adjacent_literal_reinsertion(&self, block: BlockId, dict: ValueId, key: ValueId)
        -> Option<(BlockId, &StringLiteral)>
    {
        if !self.llvm.packed_dict_values || !self.reference_dictionary(dict) {
            return None;
        }
        let constants = &self.function.memory.dict_constant_keys;
        let FixedKey::String(bytes) = constants.get(&key)? else { return None };
        if !bytes.is_ascii() || !matches!(self.string_repr(key), Representation::Ascii | Representation::Utf8 | Representation::Fixed(_)) {
            return None;
        }
        let current = &self.function.blocks[block.0];
        let position = current.ops.iter().position(|(result, _)| *result == dict)?;
        let Op::Load(local) = current.ops[position].1 else { return None };
        if current.ops[position + 1..].iter().any(|(_, op)| !matches!(op, Op::String(_))) {
            return None;
        }
        let Term::Try { success, .. } = current.end.as_ref()? else { return None };
        let next = &self.function.blocks[success.0];
        let Term::Try { operation: Fallible::DictSet(next_dict, next_key, value), .. } = next.end.as_ref()?
            else { return None };
        if constants.get(next_key) != constants.get(&key) {
            return None;
        }
        // Verified checked edges have a unique predecessor. Only literal
        // preparation and a reload of the same local can precede the store.
        if !next.ops.iter().all(|(_, op)| matches!(op, Op::Load(_) | Op::String(_)))
            || !next.ops.iter().any(|(id, op)| id == next_dict && matches!(op, Op::Load(slot) if *slot == local))
        {
            return None;
        }
        next.ops.iter().find_map(|(id, op)| match op {
            Op::String(literal) if id == value => Some((*success, literal)),
            _ => None,
        })
    }

    unsafe fn finish_reference_dict_set(&self, block: BlockId, dict: LLVMValueRef,
        key: ValueId, item: ValueId) -> LLVMValueRef
    {
        let llvm = self.llvm;
        let key_move = self.function.memory.moved_dict_keys.get(&block)
            .map_or_else(|| LLVMConstNull(llvm.ptr()), |owner| self.owners[owner]);
        let Some(&reinserted) = self.dict_reinserted.get(&block) else {
            return self.strrefdict_set(dict, key, item, key_move, self.reference_value_move(block));
        };
        let previous = LLVMGetInsertBlock(llvm.builder);
        let fallback = llvm.block(self.target, c"dict.insert.fallback");
        let done = llvm.block(self.target, c"dict.insert.done");
        llvm.branch(reinserted, done, fallback);
        llvm.at(fallback);
        let status = self.strrefdict_set(dict, key, item, key_move, self.reference_value_move(block));
        llvm.go(done);
        llvm.at(done);
        llvm.phi(llvm.int(32), vec![llvm.c_int(32, 0), status], vec![previous, fallback])
    }

    pub(super) unsafe fn checked_dict(
        &mut self,
        block: BlockId,
        op: &Fallible,
    ) -> (LLVMValueRef, LLVMValueRef) {
        let llvm = self.llvm;
        let value = |id: ValueId| self.values[id.0];
        let zero = llvm.c_int(32, 0);
        match op {
            Fallible::DictNew(dict_type, pairs) => {
                if let Some(&dict) = self.fixed_dicts.get(&block) {
                    if dict_type.reference_value() {
                        let (_, item) = pairs.last().expect("verified singleton reference dictionary");
                        llvm.store(&Ty::Str, llvm.dict_entries(dict), value(*item));
                        return (dict, zero);
                    }
                    let plan = &self.function.memory;
                    for &(key, item) in pairs {
                        let key_number = &plan.dict_constant_keys[&key];
                        let row = plan.fixed_dicts[&block]
                            .iter()
                            .position(|stored| stored == key_number)
                            .unwrap();
                        if dict_type.record_class().is_some() {
                            llvm.store(&dict_type.ty(), llvm.fixed_record_slot(dict, row), value(item));
                            continue;
                        }
                        let row = llvm.c_int(64, row as i64);
                        if !dict_type.string_key() {
                            llvm.store(&Ty::Int, llvm.dict_entry(dict, row, 0), value(key));
                        }
                        llvm.store(
                            &Ty::Int,
                            llvm.dict_entry(dict, row, 1),
                            llvm.dict_bits(value(item)),
                        );
                    }
                    return (dict, zero);
                }
                let shared = self
                    .function
                    .memory
                    .shared_slots
                    .contains(&OwnerSlot::Returned(block));
                if dict_type.string_key() || dict_type.record_class().is_some() {
                    return self.dict_new_with_checked_fill(block, pairs, shared, *dict_type);
                }
                let new = llvm.define(
                    c"pyr_native_dict_new",
                    llvm.int(32),
                    &mut [llvm.ptr(), llvm.int(64), llvm.int(64)],
                    false,
                    false,
                );
                let status = llvm.call(
                    new,
                    &mut [
                        self.dict_result,
                        llvm.c_int(64, pairs.len() as i64),
                        llvm.c_int(64, i64::from(shared)),
                    ],
                );
                let dict =
                    LLVMBuildLoad2(llvm.builder, llvm.ptr(), self.dict_result, c"dict".as_ptr());
                if !pairs.is_empty() {
                    let fill = llvm.block(self.target, c"dict.fill");
                    let done = llvm.block(self.target, c"dict.created");
                    llvm.branch(llvm.icmp(Int::LLVMIntEQ, status, zero), fill, done);
                    llvm.at(fill);
                    let put = llvm.define(
                        c"pyr_native_dict_fill",
                        LLVMVoidTypeInContext(llvm.context),
                        &mut [llvm.ptr(), llvm.int(64), llvm.int(64)],
                        false,
                        false,
                    );
                    for &(key, item) in pairs {
                        llvm.call(put, &mut [dict, value(key), llvm.dict_bits(value(item))]);
                    }
                    llvm.go(done);
                    llvm.at(done);
                }
                (dict, status)
            }
            Fallible::DictReadRefPresent(dict, row, _) => {
                if let Some(kind) = self.record_dictionary(*dict) {
                    self.record_dict_read_row(block, kind, self.dict_scan_rows[row], value(*row))
                } else {
                    self.read_reference_dict_row(block, value(*dict), value(*row), Some(self.dict_scan_rows[row]))
                }
            }
            Fallible::DictRead(dict, key) => {
                let Ty::Dict(item) = self.function.values[dict.0] else {
                    unreachable!()
                };
                let ty = item.ty();
                if self.function.memory.stable_single_record_rows.contains(&block) {
                    return self.record_dict_read_row(block, item, llvm.dict_entries(value(*dict)), llvm.c_int(64, 0));
                }
                if let Some(row) = self.function.memory.fixed_dict_row(*dict, *key) {
                    if item.reference_value() {
                        return (llvm.load(&Ty::Str, llvm.dict_entries(value(*dict))), zero);
                    }
                    if item.record_class().is_some() {
                        if let Some(&place) = self.function.memory.fixed_record_transfers.get(&block) {
                            let owner = self.owners[&OwnerSlot::Constructor(place)];
                            // The normal checked edge publishes the existing duty in the read's owner slot.
                            LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), owner);
                        }
                        return (llvm.load(&ty, llvm.fixed_record_slot(value(*dict), row)), zero);
                    }
                    let field = llvm.dict_entry(value(*dict), llvm.c_int(64, row as i64), 1);
                    return (llvm.dict_payload(&ty, field), zero);
                }
                let is_string = item.string_key();
                let row = self.dictionary_lookup(*dict, *key);
                let found = llvm.icmp(Int::LLVMIntSGE, row, llvm.c_int(64, 0));
                let hit = llvm.block(self.target, c"dict.hit");
                let miss = llvm.block(self.target, c"dict.miss");
                let done = llvm.block(self.target, c"dict.read");
                llvm.branch(found, hit, miss);
                llvm.at(hit);
                let (data, hit_status) = if item.reference_value()
                    && self.function.memory.fixed_dict_views.contains_key(dict)
                {
                    (llvm.load(&Ty::Str, llvm.dict_entries(value(*dict))), zero)
                } else if item.reference_value() {
                    self.read_reference_dict_row(block, value(*dict), row, None)
                } else if item.record_class().is_some() && self.function.memory.fixed_dict_views.contains_key(dict) {
                    (llvm.load(&ty, llvm.fixed_record_slot(value(*dict), 0)), zero)
                } else if item.pointer_value() {
                    self.record_dict_read_row(block, item, llvm.dict_entries(value(*dict)), row)
                } else {
                    let field = if is_string {
                        llvm.strdict_value_field(llvm.dict_entries(value(*dict)), row)
                    } else {
                        llvm.dict_entry(value(*dict), row, 1)
                    };
                    if let Some(&slot) = self.dict_read_slots.get(&block) {
                        LLVMBuildStore(llvm.builder, field, slot);
                    }
                    (llvm.dict_payload(&ty, field), zero)
                };
                let hit_exit = LLVMGetInsertBlock(llvm.builder);
                llvm.go(done);
                llvm.at(miss);
                let fault = if is_string {
                    self.write_string_key_error(block, *key);
                    Fault::StringKey
                } else {
                    llvm.store(&Ty::Int, self.error_key_pointer(block), value(*key));
                    Fault::Key
                };
                let miss_exit = LLVMGetInsertBlock(llvm.builder);
                llvm.go(done);
                llvm.at(done);
                let result = llvm.phi(
                    llvm.value_type(&ty),
                    vec![data, LLVMConstNull(llvm.value_type(&ty))],
                    vec![hit_exit, miss_exit],
                );
                let status = if item.managed_value() {
                    llvm.phi(llvm.int(32), vec![hit_status, llvm.status(fault)], vec![hit_exit, miss_exit])
                } else {
                    llvm.choose(found, zero, llvm.status(fault))
                };
                (result, status)
            }
            Fallible::DictSet(dict, key, item) => {
                if let Some(kind) = self.record_dictionary(*dict)
                    && let Some(row) = self.function.memory.fixed_dict_row(*dict, *key)
                {
                    llvm.store(&kind.ty(), llvm.fixed_record_slot(value(*dict), row), value(*item));
                    return (llvm.c_int(8, 0), zero);
                }
                if let Some(kind @ DictValue::IntRecord(_)) = self.record_dictionary(*dict) {
                    return (llvm.c_int(8, 0), self.int_record_dict_set(value(*dict), *key, *item, block, 0, kind));
                }
                if self.reference_dictionary(*dict) {
                    return (llvm.c_int(8, 0), self.finish_reference_dict_set(block, value(*dict), *key, *item));
                }
                if let Some(read) = self.function.memory.dict_update_reads.get(&block) {
                    let address = LLVMBuildLoad2(
                        llvm.builder,
                        llvm.ptr(),
                        self.dict_read_slots[read],
                        c"dict.update.field".as_ptr(),
                    );
                    llvm.store(&Ty::Int, address, llvm.dict_bits(value(*item)));
                    return (llvm.c_int(8, 0), zero);
                }
                if let Some(row) = self.function.memory.fixed_dict_row(*dict, *key) {
                    let field = llvm.dict_entry(value(*dict), llvm.c_int(64, row as i64), 1);
                    llvm.store(&Ty::Int, field, llvm.dict_bits(value(*item)));
                    return (llvm.c_int(8, 0), zero);
                }
                if self.string_dictionary(*dict) {
                    let slot = self
                        .function
                        .memory
                        .moved_dict_keys
                        .get(&block)
                        .map_or_else(|| LLVMConstNull(llvm.ptr()), |owner| self.owners[owner]);
                    return (
                        llvm.c_int(8, 0),
                        self.strdict_set(value(*dict), *key, *item, slot,
                            self.record_dictionary(*dict).map(|kind| (block, 0, kind))),
                    );
                }
                let set = llvm.define(
                    c"pyr_native_dict_set",
                    llvm.int(32),
                    &mut [llvm.ptr(), llvm.int(64), llvm.int(64)],
                    false,
                    false,
                );
                let status = llvm.call(
                    set,
                    &mut [value(*dict), value(*key), llvm.dict_bits(value(*item))],
                );
                (llvm.c_int(8, 0), status)
            }
            Fallible::DictReplacePresent(dict, row, item, _) => {
                if let Some(kind) = self.record_dictionary(*dict) {
                    if self.function.memory.record_dict_mode(kind) == Some(RecordListMode::Borrowed) {
                        let field = llvm.record_dict_field(kind, self.dict_scan_rows[row], value(*row), true);
                        llvm.store(&kind.ty(), field, value(*item));
                        return (llvm.c_int(8, 0), zero);
                    }
                    if let Some(release) = self.compound_dict_release(kind) {
                        let name = Self::record_dictionary_symbol(kind, c"pyr_native_record_dict_replace_take",
                            c"pyr_native_strrecord_dict_replace_take");
                        let replace = llvm.define(name, llvm.int(32),
                            &mut [llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.ptr()], false, false);
                        let status = llvm.call(replace, &mut [value(*dict), value(*row), value(*item), self.removed_record]);
                        self.release_removed_record(release);
                        return (llvm.c_int(8, 0), status);
                    }
                    let name = Self::record_dictionary_symbol(kind, c"pyr_native_record_dict_replace",
                        c"pyr_native_strrecord_dict_replace");
                    let replace = llvm.define(name, llvm.int(32),
                        &mut [llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.int(32), llvm.ptr()], false, false);
                    let [mode, move_slot] = self.record_dict_write_args(block, 0, kind);
                    return (llvm.c_int(8, 0), llvm.call(replace,
                        &mut [value(*dict), value(*row), value(*item), mode, move_slot]));
                }
                if llvm.packed_dict_values && self.static_dict_string(*item) {
                    self.replace_packed_static(self.dict_scan_rows[row], value(*row), value(*item));
                    return (llvm.c_int(8, 0), zero);
                }
                LLVMBuildStore(llvm.builder, value(*item), self.strrefdict_value);
                let replace = llvm.define(c"pyr_native_strrefdict_replace", llvm.int(32),
                    &mut [llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.int(64), llvm.ptr()],
                    false, false);
                let status = llvm.call(replace, &mut [
                    value(*dict), value(*row), self.strrefdict_value,
                    llvm.c_int(64, i64::from(self.static_dict_string(*item))),
                    self.reference_value_move(block),
                ]);
                (llvm.c_int(8, 0), status)
            }
            Fallible::DictDelete(dict, key) => {
                if self.record_dictionary(*dict).is_some()
                    && let Some(row) = self.function.memory.fixed_dict_row(*dict, *key)
                {
                    // The projection verifier proves that the only live row
                    // has just transferred its owner to the preceding read.
                    let table = value(*dict);
                    LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), llvm.fixed_record_slot(table, row));
                    llvm.store(&Ty::Int, llvm.dict_field(table, 3), llvm.c_int(64, 0));
                    return (llvm.c_int(8, 0), zero);
                }
                let is_string = self.string_dictionary(*dict);
                let reinsert = self.adjacent_literal_reinsertion(block, *dict, *key);
                let status = if let Some((next, literal)) = reinsert {
                    let replacement = llvm.string_literal(literal);
                    let key_view = self.strdict_key_view(*key);
                    let helper = llvm.define(c"pyr_native_strrefdict_reinsert_tail", llvm.int(32),
                        &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.ptr(), llvm.int(64)], false, false);
                    let status = llvm.call(helper, &mut [value(*dict), llvm.extract(key_view, 0),
                        llvm.extract(key_view, 1), llvm.extract(replacement, 0), self.packed_dict_shape(replacement)]);
                    let complete = llvm.icmp(Int::LLVMIntEQ, status, llvm.c_int(32, -1));
                    self.dict_reinserted.insert(next, complete);
                    llvm.choose(complete, zero, status)
                } else {
                    let (name, key_type, arg) = if is_string {
                        LLVMBuildStore(llvm.builder, self.strdict_key_view(*key), self.strdict_key);
                        (
                            if self.record_dictionary(*dict).is_some() {
                                c"pyr_native_strrecord_dict_delete"
                            } else if self.reference_dictionary(*dict) {
                                if self.static_dict_string(*key) {
                                    c"pyr_native_strrefdict_delete_static"
                                } else {
                                    c"pyr_native_strrefdict_delete"
                                }
                            } else {
                                c"pyr_native_strdict_delete"
                            },
                            llvm.ptr(),
                            self.strdict_key,
                        )
                    } else {
                        let name = if self.record_dictionary(*dict).is_some() {
                            c"pyr_native_record_dict_delete"
                        } else {
                            c"pyr_native_dict_delete"
                        };
                        (name, llvm.int(64), value(*key))
                    };
                    if let Some(kind) = self.record_dictionary(*dict) {
                        if let Some(release) = self.compound_dict_release(kind) {
                            let name = Self::record_dictionary_symbol(kind, c"pyr_native_record_dict_delete_take",
                                c"pyr_native_strrecord_dict_delete_take");
                            let delete = llvm.define(name, llvm.int(32), &mut [llvm.ptr(), key_type, llvm.ptr()], false, false);
                            let status = llvm.call(delete, &mut [value(*dict), arg, self.removed_record]);
                            self.release_removed_record(release);
                            status
                        } else {
                            let delete = llvm.define(name, llvm.int(32),
                                &mut [llvm.ptr(), key_type, llvm.int(32)], false, false);
                            llvm.call(delete, &mut [value(*dict), arg, self.record_dict_mode(kind)])
                        }
                    } else {
                        let delete = llvm.define(name, llvm.int(32), &mut [llvm.ptr(), key_type], false, false);
                        llvm.call(delete, &mut [value(*dict), arg])
                    }
                };
                let fault = if is_string { Fault::StringKey } else { Fault::Key };
                let miss = llvm.block(self.target, c"dict.delete.miss");
                let done = llvm.block(self.target, c"dict.delete");
                llvm.branch(
                    llvm.icmp(Int::LLVMIntEQ, status, llvm.status(fault)),
                    miss,
                    done,
                );
                llvm.at(miss);
                if is_string {
                    self.write_string_key_error(block, *key);
                } else {
                    llvm.store(&Ty::Int, self.error_key_pointer(block), value(*key));
                }
                llvm.go(done);
                llvm.at(done);
                (llvm.c_int(8, 0), status)
            }
            Fallible::DictStringKey(dict, row, _) => {
                let capture = llvm.define(
                    if self.record_dictionary(*dict).is_some() {
                        c"pyr_native_strrecord_dict_key"
                    } else if self.reference_dictionary(*dict) {
                        c"pyr_native_strrefdict_key"
                    } else {
                        c"pyr_native_strdict_key"
                    },
                    llvm.int(32),
                    &mut [llvm.ptr(), llvm.ptr(), llvm.int(64)],
                    false,
                    false,
                );
                let status = llvm.call(capture, &mut [self.strdict_key, value(*dict), value(*row)]);
                (
                    LLVMBuildLoad2(
                        llvm.builder,
                        llvm.value_type(&Ty::Str),
                        self.strdict_key,
                        c"key".as_ptr(),
                    ),
                    status,
                )
            }
            _ => unreachable!("verified dictionary operation"),
        }
    }
}

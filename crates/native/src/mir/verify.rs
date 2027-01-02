use super::*;
use super::memory::OwnerSlot;

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E1610 InvalidMir", Span(0), message)
}

fn require(ok: bool, message: &str) -> Result<(), Diagnostic> {
    if ok { Ok(()) } else { Err(invalid(message)) }
}

fn incoming(target: BlockId, function: &Function) -> Result<&Block, Diagnostic> {
    function
        .blocks
        .get(target.0)
        .ok_or_else(|| invalid("edge target does not exist"))
}

fn ty(function: &Function, value: ValueId) -> Result<&Ty, Diagnostic> {
    function
        .values
        .get(value.0)
        .ok_or_else(|| invalid("invalid SSA value"))
}

fn verify_edge(function: &Function, edge: &Edge) -> Result<(), Diagnostic> {
    let params = &incoming(edge.target, function)?.params;
    require(
        params.len() == edge.args.len(),
        "wrong block argument count",
    )?;
    for (&param, &arg) in params.iter().zip(&edge.args) {
        require(
            ty(function, param)? == ty(function, arg)?,
            "wrong block argument type",
        )?;
    }
    Ok(())
}

fn add_definition(
    defs: &mut [Option<(BlockId, usize)>],
    value: ValueId,
    block: BlockId,
    order: usize,
) -> Result<(), Diagnostic> {
    let definition = defs
        .get_mut(value.0)
        .ok_or_else(|| invalid("definition of invalid SSA value"))?;
    require(definition.is_none(), "duplicate SSA definition")?;
    *definition = Some((block, order));
    Ok(())
}

fn field_type<'a>(
    function: &Function,
    records: &'a [hir::Record],
    base: ValueId,
    index: usize,
) -> Result<&'a Ty, Diagnostic> {
    let Ty::Record(id) = ty(function, base)? else {
        return Err(invalid("field access has no record provenance"));
    };
    records
        .get(*id)
        .and_then(|record| record.fields.get(index))
        .map(|(_, ty)| ty)
        .ok_or_else(|| invalid("record field outside layout"))
}

fn arguments(function: &Function, args: &[ValueId], expected: &[Ty]) -> Result<(), Diagnostic> {
    require(
        args.len() == expected.len(),
        "incorrect call argument count",
    )?;
    for (&value, expected) in args.iter().zip(expected) {
        require(
            ty(function, value)? == expected,
            "incorrect call argument type",
        )?;
    }
    Ok(())
}

fn op_type(
    function: &Function,
    records: &[hir::Record],
    op: &Op,
) -> Result<(Ty, Vec<ValueId>), Diagnostic> {
    let result = match op {
        Op::ResetError(handler) => {
            let target = incoming(*handler, function)?;
            require(target.params.len() == 2 && target.params.iter().all(|&id| matches!(ty(function, id), Ok(&Ty::Int))),
                "error reset requires a status and source position block")?;
            (Ty::None, vec![])
        }
        Op::Const(value) => (value.ty(), vec![]),
        Op::OptionalNone(payload) => {
            require(payload.supports_optional(), "unsupported optional payload")?;
            (Ty::Optional(Box::new(payload.clone())), vec![])
        }
        Op::OptionalValue(input) => {
            let payload = ty(function, *input)?;
            require(payload.supports_optional() && !payload.reference(), "optional reference needs ownership preparation")?;
            (Ty::Optional(Box::new(payload.clone())), vec![*input])
        }
        Op::OptionalTest(input, _) => {
            require(ty(function, *input)?.optional_payload().is_some(), "presence requires an optional value")?;
            (Ty::Bool, vec![*input])
        }
        Op::OptionalGet(input, proof) => {
            let payload = optional_payload(function, *input)?;
            require(!payload.reference() && *ty(function, *proof)? == Ty::Bool,
                "reference narrowing requires ownership preparation")?;
            (payload.clone(), vec![*input, *proof])
        }
        Op::String(literal) => {
            require(literal.verified(), "invalid static string storage")?;
            (Ty::Str, vec![])
        }
        Op::Bytes(bytes) => {
            require(i64::try_from(bytes.len()).is_ok(), "invalid static bytes length")?;
            (Ty::Bytes, vec![])
        }
        Op::BytesLength(value) | Op::JsonSyntaxOffset(value) => {
            arguments(function, &[*value], &[Ty::Bytes])?;
            (Ty::Int, vec![*value])
        }
        Op::StringLength(value) => {
            require(
                ty(function, *value)? == &Ty::Str,
                "length requires an exact string",
            )?;
            (Ty::Int, vec![*value])
        }
        Op::ListLength(value) => {
            list_element(function, *value)?;
            (Ty::Int, vec![*value])
        }
        Op::ListHasIndex(list, index) => {
            list_element(function, *list)?;
            require(ty(function, *index)? == &Ty::Int, "invalid list index type")?;
            (Ty::Bool, vec![*list, *index])
        }
        Op::ListReadGuarded(list, index, proof) => {
            let element = list_element(function, *list)?;
            require(!element.ty().reference(),
                "reference list read requires layout-aware lowering")?;
            arguments(function, &[*index, *proof], &[Ty::Int, Ty::Bool])?;
            (element.ty(), vec![*list, *index, *proof])
        }
        Op::ListAdvance(index, proof) => {
            arguments(function, &[*index, *proof], &[Ty::Int, Ty::Bool])?;
            (Ty::Int, vec![*index, *proof])
        }
        Op::DictLength(dict) => {
            dict_value(function, *dict)?;
            (Ty::Int, vec![*dict])
        }
        Op::DictIteratorNext(dict, previous) => {
            require(matches!(ty(function, *dict)?, Ty::Dict(_)) && ty(function, *previous)? == &Ty::Int,
                "dictionary iterator requires an exact dictionary and a row cursor")?;
            (Ty::Int, vec![*dict, *previous])
        }
        Op::DictContains(dict, key, _) | Op::DictHasEntry(dict, key) => {
            let item = dict_value(function, *dict)?;
            let key_type = if matches!(op, Op::DictContains(..)) { item.key() } else { Ty::Int };
            arguments(function, &[*key], &[key_type])?;
            (Ty::Bool, vec![*dict, *key])
        }
        Op::DictScan(dict) => {
            dict_value(function, *dict)?;
            (Ty::Tuple(vec![Ty::Int, Ty::Bool]), vec![*dict])
        }
        Op::DictNext(dict, previous, scan) => {
            dict_value(function, *dict)?;
            arguments(
                function,
                &[*previous, *scan],
                &[Ty::Int, Ty::Tuple(vec![Ty::Int, Ty::Bool])],
            )?;
            (Ty::Int, vec![*dict, *previous, *scan])
        }
        Op::DictKeyAt(dict, row, guard) | Op::DictReadPresent(dict, row, guard) => {
            let item = dict_value(function, *dict)?;
            arguments(function, &[*row, *guard], &[Ty::Int, Ty::Bool])?;
            (
                if matches!(op, Op::DictKeyAt(..)) {
                    {
                        require(!item.string_key(), "string key requires a verified ownership edge")?;
                        Ty::Int
                    }
                } else {
                    require(!item.managed_value(), "reference value requires a verified lifetime edge")?;
                    item.ty()
                },
                vec![*dict, *row, *guard],
            )
        }
        Op::DictWritePresent(dict, row, value, guard) => {
            let item = dict_value(function, *dict)?;
            require(!item.managed_value(), "reference value requires a verified replacement edge")?;
            arguments(
                function,
                &[*row, *value, *guard],
                &[Ty::Int, item.ty(), Ty::Bool],
            )?;
            (Ty::None, vec![*dict, *row, *value, *guard])
        }
        Op::Load(local) => (
            function
                .locals
                .get(local.0)
                .ok_or_else(|| invalid("invalid local load"))?
                .clone(),
            vec![],
        ),
        Op::Store(local, value) => {
            require(
                Some(ty(function, *value)?) == function.locals.get(local.0),
                "invalid local store",
            )?;
            (Ty::None, vec![*value])
        }
        Op::Truth(value) => {
            require(
                ty(function, *value)?.truth_value(),
                "invalid truth conversion",
            )?;
            (Ty::Bool, vec![*value])
        }
        Op::Binary(op, a, b) => {
            let left = ty(function, *a)?;
            require(
                op.comparison()
                    || *left == Ty::Float && matches!(op, Binary::Add | Binary::Sub | Binary::Mul),
                "unchecked arithmetic",
            )?;
            (
                hir::binary_type(*op, left, ty(function, *b)?, Span(0))?,
                vec![*a, *b],
            )
        }
        Op::Identity(a, b, _) => {
            require(
                ty(function, *a)?.identity_reference() && ty(function, *b)?.identity_reference(),
                "identity comparison requires initialized object references",
            )?;
            (Ty::Bool, vec![*a, *b])
        }
        Op::Unary(op, value) => {
            let input = ty(function, *value)?;
            let result = match op {
                Unary::Not if input.truth_value() => Ty::Bool,
                Unary::Negate if *input == Ty::Float => Ty::Float,
                Unary::IntToFloat if *input == Ty::Int => Ty::Float,
                Unary::BoolToInt if *input == Ty::Bool => Ty::Int,
                _ => return Err(invalid("invalid unchecked unary operation")),
            };
            (result, vec![*value])
        }
        Op::Record(place, args) => {
            let id = *function
                .records
                .get(place.0)
                .ok_or_else(|| invalid("invalid record place"))?;
            let record = records
                .get(id)
                .ok_or_else(|| invalid("invalid record layout"))?;
            arguments(function, args, &record.params)?;
            (Ty::Record(id), args.clone())
        }
        Op::Field(base, index) => {
            let field = field_type(function, records, *base, *index)?;
            require(*field != Ty::Str && !(*field).optional_payload().is_some_and(Ty::reference),
                "managed field reads need an owned result or scalar projection")?;
            (field.clone(), vec![*base])
        }
        Op::StringFieldLength(base, index) => {
            require(*field_type(function, records, *base, *index)? == Ty::Str,
                "string field length requires an exact string field")?;
            (Ty::Int, vec![*base])
        }
        Op::StoreField(base, index, value) => {
            require(
                field_type(function, records, *base, *index)? == ty(function, *value)?
                    && *ty(function, *value)? != Ty::Str
                    && !ty(function, *value)?.optional_payload().is_some_and(Ty::reference),
                "record field store type mismatch",
            )?;
            (Ty::None, vec![*base, *value])
        }
        Op::Aggregate(values) => {
            let fields = values
                .iter()
                .map(|&value| ty(function, value).cloned())
                .collect::<Result<Vec<_>, _>>()?;
            require(fields.iter().all(Ty::scalar), "aggregate fields must be scalar")?;
            (Ty::Tuple(fields), values.clone())
        }
        Op::Extract(value, index) => {
            let field = match ty(function, *value)? {
                Ty::Tuple(fields) => fields.get(*index),
                Ty::Projection(fields) => fields.get(*index).map(|(_, ty)| ty),
                _ => None,
            }
            .ok_or_else(|| invalid("aggregate index outside its layout"))?;
            (field.clone(), vec![*value])
        }
    };
    Ok(result)
}

fn optional_payload(function: &Function, value: ValueId) -> Result<&Ty, Diagnostic> {
    ty(function, value)?.optional_payload().ok_or_else(|| invalid("operation requires an exact optional value"))
}

fn list_element(function: &Function, value: ValueId) -> Result<ListElement, Diagnostic> {
    let Ty::List(element) = ty(function, value)? else {
        return Err(invalid(
            "list operation requires an initialized list reference",
        ));
    };
    Ok(*element)
}

fn integer_proof(function: &Function, id: ProofId, value: ValueId) -> Result<(), Diagnostic> {
    let fact = function
        .facts
        .integer
        .get(id.0)
        .ok_or_else(|| invalid("missing exact conversion proof"))?;
    require(
        fact.revision == function.revision && function.facts.revision == function.revision,
        "stale arithmetic proof",
    )?;
    require(
        fact.value == value && ty(function, value)? == &Ty::Int,
        "proof has wrong operand",
    )?;
    // The initial verifier independently certifies literal proofs. More complex
    // proofs must add explicit inference rules before a backend uses them.
    let constant = function
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .find_map(|(id, definition)| match definition {
            Op::Const(Constant::Int(n)) if *id == value => Some(*n),
            _ => None,
        })
        .ok_or_else(|| invalid("exact conversion proof is not a literal fact"))?;
    require(
        fact.min == constant && fact.max == constant && constant.unsigned_abs() <= 1 << 53,
        "false exact conversion proof",
    )
}

fn dict_value(function: &Function, value: ValueId) -> Result<DictValue, Diagnostic> {
    match ty(function, value)? {
        Ty::Dict(item) => Ok(*item),
        _ => Err(invalid(
            "dictionary operation requires a concrete dictionary reference",
        )),
    }
}

fn try_type(
    function: &Function,
    earlier: &[Function],
    language: Language,
    records: &[hir::Record],
    op: &Fallible,
    result: &Ty,
) -> Result<Vec<ValueId>, Diagnostic> {
    let (expected, operands) = match op {
        Fallible::OptionalValue(value) => {
            let payload = ty(function, *value)?;
            require(payload.supports_optional() && payload.reference(), "invalid optional reference input")?;
            (Ty::Optional(Box::new(payload.clone())), vec![*value])
        }
        Fallible::OptionalClone(value) => {
            require(optional_payload(function, *value)?.reference(), "optional clone requires a reference payload")?;
            (ty(function, *value)?.clone(), vec![*value])
        }
        Fallible::OptionalGet(value, proof) => {
            let payload = optional_payload(function, *value)?;
            require(payload.reference() && *ty(function, *proof)? == Ty::Bool, "invalid optional reference projection")?;
            (payload.clone(), vec![*value, *proof])
        }
        Fallible::OptionalFieldRead(base, field) => {
            let field = field_type(function, records, *base, *field)?;
            require(field.optional_payload().is_some_and(Ty::reference), "expected a managed optional field")?;
            (field.clone(), vec![*base])
        }
        Fallible::OptionalFieldWrite(base, field, value) => {
            let field = field_type(function, records, *base, *field)?;
            require(field == ty(function, *value)? && field.optional_payload().is_some_and(Ty::reference),
                "optional write requires an exact managed optional field")?;
            (Ty::None, vec![*base, *value])
        }
        Fallible::StringConcat(a, b) => {
            arguments(function, &[*a, *b], &[Ty::Str, Ty::Str])?;
            (Ty::Str, vec![*a, *b])
        }
        Fallible::BytesConcat(a, b) => {
            arguments(function, &[*a, *b], &[Ty::Bytes, Ty::Bytes])?;
            (Ty::Bytes, vec![*a, *b])
        }
        Fallible::ServiceCheckpoint => (Ty::None, vec![]),
        Fallible::ServiceAwait(operation, args) => {
            let inputs = args.iter().map(|&id| ty(function, id).cloned()).collect::<Result<Vec<_>, _>>()?;
            require(operation.accepts(&inputs), "incorrect verified arguments for a service operation")?;
            (operation.result(), args.clone())
        }
        Fallible::StartupEnvironment(read) => {
            require(read.valid(), "invalid startup environment key or default")?;
            require(matches!(function.name.as_str(), super::service::state::MODULE_FACTORY | super::service::state::APP_FACTORY),
                "environment reads require a service startup factory")?;
            (read.result(), vec![])
        }
        Fallible::BytesBase64(value) => {
            arguments(function, &[*value], &[Ty::Bytes])?;
            (Ty::Bytes, vec![*value])
        }
        Fallible::BytesFromArray(value) => {
            arguments(function, &[*value], &[Ty::List(ListElement::ByteArray)])?;
            (Ty::Bytes, vec![*value])
        }
        Fallible::NativeIo(operation, args) => {
            arguments(function, args, operation.params())?;
            (operation.result(), args.clone())
        }
        Fallible::JsonScalarRecordArgs(bytes, class, window) => {
            arguments(function, &[*bytes], &[Ty::Bytes])?;
            let shape = hir::json_shape(records, *class).ok_or_else(|| invalid("invalid native JSON record schema"))?;
            let mut inputs = vec![*bytes];
            if let Some(token) = window {
                arguments(function, &[*token], &[Ty::Int])?;
                inputs.push(*token);
            }
            (Ty::Tuple(shape.transport_types()), inputs)
        }
        Fallible::JsonArrayNext(bytes, range, cursor) => {
            arguments(function, &[*bytes, *range, *cursor], &[Ty::Bytes, Ty::Int, Ty::Int])?;
            (Ty::Tuple(vec![Ty::Int, Ty::Int]), vec![*bytes, *range, *cursor])
        }
        Fallible::JsonEncode(value, output) => {
            let expected = match *output {
                hir::JsonOutput::Record(class) | hir::JsonOutput::RecordList(class) => {
                    require(hir::json_output_shape(records, class).is_some(), "invalid native JSON output schema")?;
                    if matches!(output, hir::JsonOutput::Record(_)) { Ty::Record(class) }
                    else { Ty::List(ListElement::Record(class)) }
                }
                hir::JsonOutput::String => Ty::Str,
            };
            arguments(function, &[*value], &[expected])?;
            (Ty::Bytes, vec![*value])
        }
        Fallible::JsonMaterializeString(bytes, range, nullable) => {
            arguments(function, &[*bytes, *range], &[Ty::Bytes, Ty::Int])?;
            let result = if *nullable { Ty::Optional(Box::new(Ty::Str)) } else { Ty::Str };
            (result, vec![*bytes, *range])
        }
        Fallible::StringFieldRead(base, field) => {
            require(*field_type(function, records, *base, *field)? == Ty::Str,
                "checked string field read requires an exact string field")?;
            (Ty::Str, vec![*base])
        }
        Fallible::StringFieldWrite(base, field, value) => {
            require(*field_type(function, records, *base, *field)? == Ty::Str
                && *ty(function, *value)? == Ty::Str, "checked string field write requires an exact string field")?;
            (Ty::None, vec![*base, *value])
        }
        Fallible::StringIndex(value, index) => {
            arguments(function, &[*value, *index], &[Ty::Str, Ty::Int])?;
            (Ty::Str, vec![*value, *index])
        }
        Fallible::BytesIndex(value, index) => {
            arguments(function, &[*value, *index], &[Ty::Bytes, Ty::Int])?;
            (Ty::Int, vec![*value, *index])
        }
        Fallible::BytesSlice(value, lower, upper, step) => {
            arguments(function, &[*value, *lower, *upper], &[Ty::Bytes, Ty::Int, Ty::Int])?;
            require(*step <= 1, "invalid native bytes slice step")?;
            (Ty::Bytes, vec![*value, *lower, *upper])
        }
        Fallible::StringSlice(value, lower, upper, step) => {
            arguments(
                function,
                &[*value, *lower, *upper],
                &[Ty::Str, Ty::Int, Ty::Int],
            )?;
            require(*step <= 1, "invalid native string slice step")?;
            (Ty::Str, vec![*value, *lower, *upper])
        }
        Fallible::ListNew(element, values) => {
            for &value in values {
                require(
                    ty(function, value)? == &element.ty(),
                    "invalid list element type",
                )?;
            }
            if *element == ListElement::ByteArray {
                let literal_bytes: BTreeSet<_> = function.blocks.iter().flat_map(|block| &block.ops)
                    .filter_map(|(id, op)| match op {
                        Op::Const(Constant::Int(n)) if (0..=255).contains(n) => Some(*id),
                        _ => None,
                    }).collect();
                require(values.iter().all(|value| literal_bytes.contains(value)),
                    "bytearray initialization needs verified literal octets")?;
            }
            (Ty::List(*element), values.clone())
        }
        Fallible::ListRead(list, index) | Fallible::ListPop(list, index) => {
            let element = list_element(function, *list)?;
            require(ty(function, *index)? == &Ty::Int, "invalid list index type")?;
            (element.ty(), vec![*list, *index])
        }
        Fallible::ListPopLast(list) => (list_element(function, *list)?.ty(), vec![*list]),
        Fallible::ListWrite(list, index, value) => {
            let element = list_element(function, *list)?;
            arguments(function, &[*index, *value], &[Ty::Int, element.ty()])?;
            (Ty::None, vec![*list, *index, *value])
        }
        Fallible::ListAppend(list, value) => {
            let element = list_element(function, *list)?;
            require(
                ty(function, *value)? == &element.ty(),
                "invalid list append type",
            )?;
            (Ty::None, vec![*list, *value])
        }
        Fallible::ListSlice(list, lower, upper, step) => {
            let element = list_element(function, *list)?;
            arguments(function, &[*lower, *upper], &[Ty::Int, Ty::Int])?;
            require(*step <= 1, "invalid native list slice step")?;
            (Ty::List(element), vec![*list, *lower, *upper])
        }
        Fallible::DictNew(item, pairs) => {
            let mut inputs = Vec::with_capacity(pairs.len() * 2);
            for &(key, value) in pairs {
                arguments(function, &[key, value], &[item.key(), item.ty()])?;
                inputs.extend([key, value]);
            }
            (Ty::Dict(*item), inputs)
        }
        Fallible::DictRead(dict, key) | Fallible::DictDelete(dict, key) => {
            let item = dict_value(function, *dict)?;
            arguments(function, &[*key], &[item.key()])?;
            (
                if matches!(op, Fallible::DictRead(..)) {
                    item.ty()
                } else {
                    Ty::None
                },
                vec![*dict, *key],
            )
        }
        Fallible::DictSet(dict, key, value) => {
            let item = dict_value(function, *dict)?;
            arguments(function, &[*key, *value], &[item.key(), item.ty()])?;
            (Ty::None, vec![*dict, *key, *value])
        }
        Fallible::DictReplacePresent(dict, row, value, guard) => {
            let item = dict_value(function, *dict)?;
            require(item.managed_value(), "replacement needs a reference value")?;
            arguments(function, &[*row, *value, *guard], &[Ty::Int, item.ty(), Ty::Bool])?;
            (Ty::None, vec![*dict, *row, *value, *guard])
        }
        Fallible::DictStringKey(dict, row, guard) => {
            require(dict_value(function, *dict)?.string_key(), "string entry requires a string dictionary")?;
            arguments(function, &[*row, *guard], &[Ty::Int, Ty::Bool])?;
            (Ty::Str, vec![*dict, *row, *guard])
        }
        Fallible::DictReadRefPresent(dict, row, guard) => {
            let item = dict_value(function, *dict)?;
            require(item.managed_value(), "row read needs a reference value")?;
            arguments(function, &[*row, *guard], &[Ty::Int, Ty::Bool])?;
            (item.ty(), vec![*dict, *row, *guard])
        }
        Fallible::Binary(op, a, b) => {
            require(
                matches!(
                    op,
                    Binary::Add
                        | Binary::Sub
                        | Binary::Mul
                        | Binary::Divide
                        | Binary::FloorDivide
                        | Binary::Modulo
                ),
                "unsupported checked operator",
            )?;
            let left = ty(function, *a)?;
            require(
                *left == Ty::Int && *op != Binary::Divide
                    || *left == Ty::Float && *op == Binary::Divide,
                "invalid checked scalar operands",
            )?;
            (
                hir::binary_type(*op, left, ty(function, *b)?, Span(0))?,
                vec![*a, *b],
            )
        }
        Fallible::Negate(value) => {
            require(
                ty(function, *value)? == &Ty::Int,
                "invalid checked negation",
            )?;
            (Ty::Int, vec![*value])
        }
        Fallible::IntDivide(a, b, proofs) => {
            require(
                ty(function, *a)? == &Ty::Int && ty(function, *b)? == &Ty::Int,
                "int division operand type",
            )?;
            if let Some((a_proof, b_proof)) = proofs {
                integer_proof(function, *a_proof, *a)?;
                integer_proof(function, *b_proof, *b)?;
            }
            (Ty::Float, vec![*a, *b])
        }
        Fallible::Record(place, args) => {
            op_type(function, records, &Op::Record(*place, args.clone()))?
        }
        Fallible::Call(id, args) => {
            let callee = earlier
                .get(*id)
                .ok_or_else(|| invalid("call target is not a resolved non-recursive function"))?;
            arguments(function, args, &callee.params)?;
            (callee.result.clone(), args.clone())
        }
        Fallible::Print(value) => {
            require(
                matches!(
                    ty(function, *value)?,
                    Ty::Int | Ty::Bool | Ty::None | Ty::Str
                ),
                "invalid output payload",
            )?;
            (Ty::None, vec![*value])
        }
        Fallible::Input => {
            require(
                language == Language::Native,
                "input is unavailable in Python Subset",
            )?;
            (Ty::Int, vec![])
        }
        Fallible::Bridge(value, _) => {
            require(
                ty(function, *value)? == &Ty::Int,
                "bridge only supports the scalar probe",
            )?;
            (Ty::Int, vec![*value])
        }
        Fallible::Raise(fault) => {
            require(
                !matches!(fault, Fault::Key | Fault::StringKey),
                "KeyError requires an initialized original key",
            )?;
            require(*fault != Fault::ValueMessage, "ValueError requires an initialized message")?;
            // A binding fault always has a nonzero status before a call or allocation is emitted.
            require(result.scalar() || *fault == Fault::CallBinding, "an error edge cannot fabricate an object")?;
            (result.clone(), vec![])
        }
    };
    require(&expected == result, "wrong checked success payload type")?;
    Ok(operands)
}

fn verify_function(
    function: &mut Function,
    earlier: &[Function],
    records: &[hir::Record],
    language: Language,
) -> Result<BTreeSet<BlockId>, Diagnostic> {
    let size = function.blocks.len();
    function.constructs_string_fields = function.records.iter().any(|&class| {
        records.get(class).is_some_and(|record| record.fields.iter().any(|(_, ty)| ty.string_storage()))
    });
    require(
        size != 0 && function.blocks[0].params.is_empty(),
        "invalid entry block",
    )?;
    require(
        function.locals.starts_with(&function.params),
        "parameters do not match entry locals",
    )?;
    for ty in function.values.iter().chain(&function.locals).chain(std::iter::once(&function.result)) {
        if let Some(payload) = ty.optional_payload() {
            require(payload.supports_optional(), "invalid optional payload")?;
            if let Ty::Record(class) = payload {
                require(*class < records.len(), "optional record has no exact native class")?;
            }
        }
        if let Ty::List(ListElement::Record(class)) = ty {
            require(*class < records.len(), "record list element has no exact native class")?;
        }
        if let Some(class) = storage_record_class(ty) {
            require(class < records.len(), "container element has no exact native class")?;
        }
    }
    require(
        !matches!(function.result, Ty::Projection(_)),
        "object escapes through function return",
    )?;
    require(
        function.values.len() == function.physical.len()
            && function
                .values
                .iter()
                .zip(&function.physical)
                .all(|(ty, physical)| {
                    if *ty == Ty::Str {
                        matches!(
                            physical,
                            PhysicalType::String
                                | PhysicalType::DirectString
                                | PhysicalType::RootedString
                                | PhysicalType::StringCarrier
                                | PhysicalType::StringCodePoint
                        )
                    } else {
                        PhysicalType::from(ty) == *physical
                    }
                }),
        "inconsistent physical type table",
    )?;
    let mut defs = vec![None; function.values.len()];
    let mut successors = vec![Vec::new(); size];
    let mut predecessors = vec![BTreeSet::new(); size];
    let handler_entries: BTreeSet<_> = function.failure_targets.values().copied().collect();
    require(
        function.failure_targets.keys().all(|block| block.0 < size),
        "failure edge has no producer block",
    )?;
    if function.local_exception_flow || !handler_entries.is_empty() {
        verify_local_exception_storage(function)?;
    }
    for (index, block) in function.blocks.iter().enumerate() {
        for &param in &block.params {
            add_definition(&mut defs, param, BlockId(index), 0)?;
        }
        for (index_op, (value, _)) in block.ops.iter().enumerate() {
            add_definition(&mut defs, *value, BlockId(index), index_op + 1)?;
        }
        let end = block
            .end
            .as_ref()
            .ok_or_else(|| invalid("unterminated block"))?;
        successors[index] = match end {
            Term::Jump(edge) => {
                verify_edge(function, edge)?;
                vec![edge.target]
            }
            Term::If(condition, yes, no) => {
                require(ty(function, *condition)? == &Ty::Bool, "branch needs i1")?;
                verify_edge(function, yes)?;
                verify_edge(function, no)?;
                vec![yes.target, no.target]
            }
            Term::Return(_) | Term::Throw { .. } | Term::Propagate { .. } => vec![],
            Term::Try { success, .. } => {
                require(
                    incoming(*success, function)?.params.len() == 1,
                    "checked edge needs one success parameter",
                )?;
                vec![*success]
            }
        };
        if let Some(&failure) = function.failure_targets.get(&BlockId(index)) {
            require(matches!(end, Term::Try { .. } | Term::Throw { .. } | Term::Propagate { .. })
                    && !successors[index].contains(&failure), "invalid failure edge")?;
            let target = incoming(failure, function)?;
            require(target.params.len() == 2 && target.params.iter().all(|&id| matches!(ty(function, id), Ok(&Ty::Int))),
                "failure edge requires status and source position parameters")?;
            successors[index].push(failure);
        }
        for target in &successors[index] {
            predecessors[target.0].insert(BlockId(index));
        }
    }
    for handler in &handler_entries {
        require(predecessors[handler.0].iter().all(|pred| function.failure_targets.get(pred) == Some(handler)),
            "error status cannot enter from a normal edge")?;
    }
    require(predecessors[0].is_empty(), "entry cannot be reentered")?;
    require(defs.iter().all(Option::is_some), "undefined SSA value")?;
    let mut reachable = BTreeSet::new();
    let mut pending = vec![BlockId(0)];
    while let Some(block) = pending.pop() {
        if reachable.insert(block) {
            pending.extend(&successors[block.0]);
        }
    }
    let mut dominates = vec![reachable.clone(); size];
    dominates[0] = BTreeSet::from([BlockId(0)]);
    let mut changed = true;
    while changed {
        changed = false;
        for &block in reachable.iter().filter(|block| block.0 != 0) {
            let mut common = reachable.clone();
            for pred in predecessors[block.0].intersection(&reachable) {
                common.retain(|item| dominates[pred.0].contains(item));
            }
            common.insert(block);
            if dominates[block.0] != common {
                dominates[block.0] = common;
                changed = true;
            }
        }
    }
    let mut initialized = vec![None; size];
    initialized[0] = Some(
        (0..function.params.len())
            .map(LocalId)
            .collect::<BTreeSet<_>>(),
    );
    pending.push(BlockId(0));
    while let Some(block) = pending.pop() {
        let mut state = initialized[block.0].clone().unwrap();
        for (_, op) in &function.blocks[block.0].ops {
            if let Op::Store(local, _) = op {
                state.insert(*local);
            }
        }
        for next in &successors[block.0] {
            let merged = initialized[next.0].as_ref().map_or_else(
                || state.clone(),
                |old| old.intersection(&state).copied().collect(),
            );
            if initialized[next.0].as_ref() != Some(&merged) {
                initialized[next.0] = Some(merged);
                pending.push(*next);
            }
        }
    }
    let mut places = BTreeSet::new();
    for (idx, block) in function.blocks.iter().enumerate() {
        let id = BlockId(idx);
        let check_uses = |uses: Vec<ValueId>, order| -> Result<(), Diagnostic> {
            for value in uses {
                let (block, def_order) = defs
                    .get(value.0)
                    .and_then(|item| *item)
                    .ok_or_else(|| invalid("use of undefined SSA value"))?;
                require(
                    if block == id {
                        def_order < order
                    } else {
                        !reachable.contains(&id) || dominates[idx].contains(&block)
                    },
                    "SSA definition does not dominate use",
                )?;
            }
            Ok(())
        };
        let mut state = initialized[idx].clone();
        for (order, (id, op)) in block.ops.iter().enumerate() {
            let (expected, uses) = op_type(function, records, op)?;
            check_uses(uses, order + 1)?;
            let result = ty(function, *id)?;
            if let (Ty::Projection(fields), Op::Aggregate(_)) = (result, op) {
                require(
                    expected == Ty::Tuple(fields.iter().map(|(_, ty)| ty.clone()).collect()),
                    "projection shape mismatch",
                )?;
            } else {
                require(result == &expected, "wrong instruction result type")?;
            }
            match op {
                Op::DictNext(dict, previous, scan) => {
                    let valid = defs[scan.0].is_some_and(|(preheader, pos)| {
                        let setup = &function.blocks[preheader.0];
                        let valid_preheader = pos != 0
                            && matches!(setup.ops[pos - 1].1, Op::DictScan(source) if source == *dict)
                            && matches!(&setup.end, Some(Term::Jump(edge))
                                if edge.target == BlockId(idx) && edge.args.len() == 1
                                && defs[edge.args[0].0].is_some_and(|(site, at)| site == preheader
                                    && at != 0 && matches!(setup.ops[at - 1].1, Op::Const(Constant::Int(-1)))));
                        valid_preheader && block.params == [*previous] && predecessors[idx].iter().all(|pred| {
                            *pred == preheader || matches!(&function.blocks[pred.0].end,
                                Some(Term::Jump(edge)) if edge.target == BlockId(idx) && edge.args == [*id])
                        })
                    });
                    require(
                        valid,
                        "dictionary scan requires stable preheader and advancing edges",
                    )?;
                }
                Op::DictHasEntry(dict, row) => {
                    require(
                        defs[row.0].is_some_and(|(block, pos)| {
                            block == BlockId(idx)
                                && pos != 0
                                && matches!(function.blocks[idx].ops[pos - 1].1,
                            Op::DictNext(source, _, _) | Op::DictIteratorNext(source, _) if source == *dict)
                        }),
                        "dictionary iteration guard requires a current row from its own dictionary",
                    )?;
                }
                Op::DictKeyAt(dict, row, proof)
                | Op::DictReadPresent(dict, row, proof)
                | Op::DictWritePresent(dict, row, _, proof) => {
                    let valid = defs[proof.0].is_some_and(|(header, _)| {
                        let source = &function.blocks[header.0];
                        matches!(source.ops.last(), Some((value, Op::DictHasEntry(a, b)))
                            if value == proof && a == dict && b == row)
                            && matches!(&source.end, Some(Term::If(cond, yes, no)) if cond == proof
                                && yes.target != no.target && predecessors[yes.target.0] == BTreeSet::from([header])
                                && dominates[idx].contains(&yes.target))
                    });
                    require(
                        valid,
                        "dictionary row access requires a dominating current-row proof",
                    )?;
                }
                Op::ListReadGuarded(list, index, proof) => {
                    let valid = order == 0
                        && predecessors[idx].len() == 1
                        && predecessors[idx].first().is_some_and(|pred| {
                            let source = &function.blocks[pred.0];
                            matches!(source.ops.last(), Some((id, Op::ListHasIndex(a, b)))
                                if id == proof && a == list && b == index)
                                && matches!(&source.end, Some(Term::If(cond, yes, no))
                                    if cond == proof && yes.target.0 == idx && no.target.0 != idx)
                        });
                    require(
                        valid,
                        "list read requires the current bounds proof on its only incoming edge",
                    )?;
                }
                Op::ListAdvance(index, proof) => {
                    let valid = defs[proof.0].is_some_and(|(block, _)| {
                        let source = &function.blocks[block.0];
                        matches!(source.ops.last(), Some((id, Op::ListHasIndex(_, cursor)))
                            if id == proof && cursor == index)
                            && matches!(&source.end, Some(Term::If(cond, yes, no))
                                if cond == proof && yes.target != no.target
                                    && predecessors[yes.target.0] == BTreeSet::from([block])
                                    && (!reachable.contains(&BlockId(idx)) || dominates[idx].contains(&yes.target)))
                    });
                    require(
                        valid,
                        "list cursor advance requires a dominating success edge",
                    )?;
                }
                Op::Load(local) => require(
                    state.as_ref().is_none_or(|state| state.contains(local)),
                    "load from an uninitialized place",
                )?,
                Op::Store(local, _) => {
                    if let Some(state) = &mut state {
                        state.insert(*local);
                    }
                }
                Op::OptionalGet(value, proof) => {
                    require(optional_guard(function, &defs, &predecessors, &dominates, idx, *value, *proof),
                        "optional projection requires a dominating active alternative")?;
                }
                Op::Record(place, _) => {
                    let class = function.records[place.0];
                    require(records[class].fields.iter().all(|(_, ty)| !ty.string_storage()),
                        "string field construction requires checked preparation")?;
                    require(places.insert(*place), "multiple allocations share a record place")?;
                }
                _ => {}
            }
        }
        let mut uses = Vec::new();
        match block.end.as_ref().unwrap() {
            Term::Jump(edge) => uses.extend(&edge.args),
            Term::If(condition, a, b) => {
                uses.push(*condition);
                uses.extend(&a.args);
                uses.extend(&b.args);
            }
            Term::Return(value) => {
                require(
                    ty(function, *value)? == &function.result,
                    "return type mismatch",
                )?;
                uses.push(*value);
            }
            Term::Throw { fault, message, .. } => {
                require(matches!(fault, Fault::Value | Fault::CallBinding | Fault::Index | Fault::ZeroDivision
                    | Fault::Memory | Fault::Overflow | Fault::StopIteration | Fault::ValueMessage
                    | Fault::NoActiveException | Fault::ServiceHttp),
                    "explicit raise requires a supported exception")?;
                require((*fault == Fault::ValueMessage) == message.is_some(),
                    "explicit error message disagrees with the exception kind")?;
                if let Some(message) = message {
                    require(ty(function, *message)? == &Ty::Str, "explicit error message must be a string")?;
                    uses.push(*message);
                }
            }
            Term::Propagate { status, site } => {
                ty(function, *status)?;
                ty(function, *site)?;
                let entry = defs[status.0].map(|(block, _)| block);
                require(entry.is_some_and(|entry| function.blocks[entry.0].params.as_slice() == [*status, *site]
                    && (handler_entries.contains(&entry)
                        || entry == id && !reachable.contains(&entry) && predecessors[entry.0].is_empty())),
                    "re-raise requires an active exception and its source position")?;
                uses.extend([*status, *site]);
            }
            Term::Try {
                operation, success, ..
            } => {
                require(
                    predecessors[success.0] == BTreeSet::from([id]),
                    "checked result has a second predecessor",
                )?;
                let result = ty(function, function.blocks[success.0].params[0])?;
                uses = try_type(function, earlier, language, records, operation, result)?;
                if let Fallible::OptionalGet(value, proof) = operation {
                    require(optional_guard(function, &defs, &predecessors, &dominates, idx, *value, *proof),
                        "optional projection requires a dominating active alternative")?;
                }
                if let Fallible::DictStringKey(dict, row, proof)
                    | Fallible::DictReadRefPresent(dict, row, proof)
                    | Fallible::DictReplacePresent(dict, row, _, proof) = operation
                {
                    let valid = defs[proof.0].is_some_and(|(header, _)| {
                        let source = &function.blocks[header.0];
                        matches!(source.ops.last(), Some((value, Op::DictHasEntry(a, b)))
                            if value == proof && a == dict && b == row)
                            && matches!(&source.end, Some(Term::If(cond, yes, no)) if cond == proof
                                && yes.target != no.target && predecessors[yes.target.0] == BTreeSet::from([header])
                                && dominates[idx].contains(&yes.target))
                    });
                    require(valid, "string key capture or value replacement requires a dominating current-row proof")?;
                }
                if let Fallible::Record(place, _) = operation {
                    require(
                        places.insert(*place),
                        "multiple allocations share a record place",
                    )?;
                }
            }
        }
        check_uses(uses, block.ops.len() + 1)?;
    }
    verify_error_resets(function, &reachable, &successors, &dominates)?;
    verify_record_reuse(function, &successors, &dominates, &defs)?;
    function.loop_latches = reachable
        .iter()
        .filter_map(|&block| match &function.blocks[block.0].end {
            Some(Term::Jump(edge)) if dominates[block.0].contains(&edge.target) => {
                Some((block, edge.target))
            }
            _ => None,
        })
        .collect();
    Ok(reachable)
}

fn optional_guard(function: &Function, defs: &[Option<(BlockId, usize)>], predecessors: &[BTreeSet<BlockId>],
    dominates: &[BTreeSet<BlockId>], target: usize, value: ValueId, proof: ValueId) -> bool
{
    defs[proof.0].is_some_and(|(header, position)| {
        let source = &function.blocks[header.0];
        let Some((_, Op::OptionalTest(input, invert))) = position.checked_sub(1).and_then(|i| source.ops.get(i))
            else { return false; };
        let Some(Term::If(condition, yes, no)) = &source.end else { return false; };
        let active = if *invert { no.target } else { yes.target };
        *input == value && *condition == proof && yes.target != no.target
            && predecessors[active.0] == BTreeSet::from([header]) && dominates[target].contains(&active)
    })
}

fn owned_exception_candidate(operation: &Fallible, ty: &Ty) -> bool {
    match ty {
        Ty::Record(_) => matches!(operation, Fallible::Record(..) | Fallible::Call(..)),
        Ty::Bytes => matches!(operation, Fallible::Call(..) | Fallible::BytesConcat(..) | Fallible::BytesBase64(..)
            | Fallible::ServiceAwait(hir::ServiceOperation::TcpExchange
                | hir::ServiceOperation::Http(hir::HttpOperation::Get | hir::HttpOperation::Post | hir::HttpOperation::Json)
                | hir::ServiceOperation::Postgres(hir::PostgresOperation::FetchBytes), _)
            | Fallible::NativeIo(IoKind::AwaitTcpReceive | IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite, _)),
        _ => false,
    }
}

fn verify_local_exception_storage(function: &Function) -> Result<(), Diagnostic> {
    let error = "local exception handlers require stable or independently held reference values";
    for block in &function.blocks {
        for (_, op) in &block.ops {
            if let Op::Store(local, _) = op && local.0 < function.params.len() {
                require(function.params[local.0].scalar(), error)?;
            }
        }
    }
    let mut stable = BTreeSet::new();
    loop {
        let before = stable.len();
        for (index, block) in function.blocks.iter().enumerate() {
            for (param_index, &value) in block.params.iter().enumerate() {
                if function.values[value.0].scalar() {
                    continue;
                }
                let incoming: Vec<_> = function.blocks.iter()
                    .filter_map(|block| match &block.end {
                        Some(Term::Jump(edge)) if edge.target == BlockId(index) => {
                            Some(edge.args.get(param_index).is_some_and(|value| stable.contains(value)))
                        }
                        Some(Term::If(_, yes, no)) if yes.target == BlockId(index) || no.target == BlockId(index) => Some(false),
                        Some(Term::Try { success, operation, .. }) if *success == BlockId(index) => {
                            // The memory verifier checks the temporary's cleanup after placing its result.
                            Some(owned_exception_candidate(operation, &function.values[value.0]))
                        }
                        _ => None,
                    }).collect();
                if !incoming.is_empty() && incoming.into_iter().all(|durable| durable) {
                    stable.insert(value);
                }
            }
            for (value, op) in &block.ops {
                let borrowed = match op {
                    Op::String(_) | Op::Bytes(_) => true,
                    Op::Load(local) if local.0 < function.params.len() => true,
                    Op::Load(local) => {
                        function.blocks.iter().flat_map(|block| &block.ops).all(|(_, op)| {
                            !matches!(op, Op::Store(target, source) if target == local && !stable.contains(source))
                        })
                    }
                    _ => false,
                };
                if borrowed {
                    stable.insert(*value);
                }
            }
        }
        if stable.len() == before {
            break;
        }
    }
    require(function.values.iter().enumerate().all(|(id, ty)| ty.scalar() || stable.contains(&ValueId(id))), error)
}

fn verify_exception_owners(function: &Function) -> Result<(), Diagnostic> {
    let plan = &function.memory;
    let error = "owned values across local exception edges require a verified cleanup plan";
    for (index, block) in function.blocks.iter().enumerate() {
        let Some(Term::Try { operation, success, .. }) = &block.end else { continue };
        let ty = &function.values[function.blocks[success.0].params[0].0];
        if *ty == Ty::Bytes && owned_exception_candidate(operation, ty) {
            require(plan.owner_slots.contains(&OwnerSlot::Returned(BlockId(index))), error)?;
        }
    }
    for &slot in &plan.owner_slots {
        let (producer, success) = match slot {
            OwnerSlot::Returned(producer) => {
                let Some(Term::Try { operation, success, .. }) = &function.blocks[producer.0].end
                    else { return Err(invalid(error)); };
                let ty = &function.values[function.blocks[success.0].params[0].0];
                require(matches!((operation, ty), (Fallible::Call(..), Ty::Record(_)))
                    || *ty == Ty::Bytes && owned_exception_candidate(operation, ty), error)?;
                (producer, *success)
            }
            OwnerSlot::Constructor(place) => function.blocks.iter().enumerate().find_map(|(index, block)| {
                match block.end {
                    Some(Term::Try { operation: Fallible::Record(actual, _), success, .. }) if actual == place =>
                        Some((BlockId(index), success)),
                    _ => None,
                }
            }).ok_or_else(|| invalid(error))?,
            OwnerSlot::Local(local) => {
                // A shared local retains its own reference when the store
                // executes. The source temporary keeps its separate slot.
                require(matches!(function.locals[local.0], Ty::Record(_))
                    && plan.shared_slots.contains(&slot), "exception-owned local needs shared record storage")?;
                let mut stores = function.blocks.iter().enumerate().flat_map(|(index, block)| {
                    block.ops.iter().filter_map(move |(_, op)| match op {
                        Op::Store(target, _) if *target == local => Some(BlockId(index)),
                        _ => None,
                    })
                });
                let (Some(placed), None) = (stores.next(), stores.next())
                    else { return Err(invalid("exception-owned local must have a single store")) };
                (placed, placed)
            }
            OwnerSlot::Loaded(value) => {
                // A verified load from a shared local may hold a second token
                // for a pending return. It is released separately from the local.
                require(matches!(function.values[value.0], Ty::Record(_))
                    && plan.shared_slots.contains(&slot), error)?;
                let block = function.blocks.iter().enumerate().find_map(|(index, block)| {
                    block.ops.iter().find_map(|(defined, op)| match op {
                        Op::Load(local) if *defined == value && plan.shared_slots.contains(&OwnerSlot::Local(*local)) =>
                            Some(BlockId(index)),
                        _ => None,
                    })
                }).ok_or_else(|| invalid(error))?;
                (block, block)
            }
        };
        require((!matches!(slot, OwnerSlot::Constructor(_))
                || matches!(function.values[function.blocks[success.0].params[0].0], Ty::Record(_)))
            && !plan.recycled.contains(&slot)
            && plan.record_local_moves.is_empty()
            && !plan.record_slot_moves.values().any(|slots| slots.contains(&slot))
            && !plan.shared_record_dict_moves.values().any(|owner| *owner == slot)
            && !plan.shared_record_list_moves.values().any(|place| OwnerSlot::Constructor(*place) == slot)
            && !plan.infallible_field_initializations.values().any(|initializer| {
                initializer.moves.values().any(|place| OwnerSlot::Constructor(*place) == slot)
                    || initializer.moved_returned_owners.values().any(|site| OwnerSlot::Returned(*site) == slot)
            })
            && !plan.field_iteration_drops.values().any(|slots| slots.contains(&slot)),
            "exception-owned record cannot be moved or recycled without tracking the new obligation")?;
        let mut normal_lifetime = memory::downstream(function, success);
        require(!normal_lifetime.contains(&producer), "exception-owned record has a repeated producer")?;
        normal_lifetime.insert(success);
        for block in normal_lifetime {
            let term = function.blocks[block.0].end.as_ref().unwrap();
            if matches!(term, Term::Return(_))
                || matches!(term, Term::Try { .. } | Term::Throw { .. } | Term::Propagate { .. })
                    && !function.failure_targets.contains_key(&block)
            {
                require(plan.cleanups.get(&block).is_some_and(|cleanup| cleanup.owners.contains(&slot)),
                    "owned record from a local exception edge is missing exit cleanup")?;
            }
        }
    }
    Ok(())
}

fn before_block(start: BlockId, boundary: BlockId, successors: &[Vec<BlockId>]) -> BTreeSet<BlockId> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![start];
    while let Some(block) = pending.pop() {
        if block != boundary && seen.insert(block) {
            pending.extend(&successors[block.0]);
        }
    }
    seen
}

fn verify_error_resets(
    function: &Function, reachable: &BTreeSet<BlockId>, successors: &[Vec<BlockId>],
    dominates: &[BTreeSet<BlockId>],
) -> Result<(), Diagnostic> {
    let mut resets = BTreeMap::new();
    for &block in reachable {
        for (_, op) in &function.blocks[block.0].ops {
            if let Op::ResetError(handler) = op {
                require(resets.insert(*handler, block).is_none(), "a handler needs one error preparation site")?;
            }
        }
    }
    for (&handler, &reset) in &resets {
        let status = function.blocks[handler.0].params[0];
        require(!before_block(reset, handler, successors).iter().any(|block| {
            matches!(function.blocks[block.0].end, Some(Term::Propagate { status: old, .. }) if old == status)
        }), "error preparation would discard an active exception")?;
        let after_handler = before_block(handler, reset, successors);
        require(function.failure_targets.iter().filter(|&(_, &target)| target == handler)
            .all(|(producer, _)| !reachable.contains(producer)
                || dominates[producer.0].contains(&reset) && !after_handler.contains(producer)),
            "a repeated handler needs an error reset before reentry")?;
    }
    require(function.failure_targets.iter().all(|(producer, handler)| !reachable.contains(producer)
        || resets.contains_key(handler)), "error edge has no preparation site")?;
    Ok(())
}

fn verify_record_reuse(
    function: &Function,
    successors: &[Vec<BlockId>],
    dominates: &[BTreeSet<BlockId>],
    defs: &[Option<(BlockId, usize)>],
) -> Result<(), Diagnostic> {
    for (idx, block) in function.blocks.iter().enumerate() {
        for &(record, ref op) in &block.ops {
            if !matches!(op, Op::Record(..)) {
                continue;
            }
            let origin = BlockId(idx);
            let mut visited = BTreeSet::new();
            let mut pending = successors[idx].clone();
            while let Some(block) = pending.pop() {
                if block == origin {
                    break;
                }
                if visited.insert(block) {
                    pending.extend(&successors[block.0]);
                }
            }
            // Check the return path independently of expression-level escape checks.
            let cyclic = successors[idx]
                .iter()
                .chain(visited.iter().flat_map(|id| &successors[id.0]))
                .any(|id| *id == origin);
            if !cyclic {
                continue;
            }
            let mut local_stores = BTreeMap::new();
            for (block, body) in function.blocks.iter().enumerate() {
                for (order, (_, op)) in body.ops.iter().enumerate() {
                    if let Op::Store(local, value) = op
                        && *value == record
                    {
                        require(
                            local_stores
                                .insert(*local, (BlockId(block), order))
                                .is_none(),
                            "recurrent record published to the same local by different definitions",
                        )?;
                    }
                }
                let end = body.end.as_ref().unwrap();
                let edge_uses = |edge: &Edge| edge.args.contains(&record);
                require(
                    !match end {
                        Term::Jump(edge) => edge_uses(edge),
                        Term::If(_, yes, no) => edge_uses(yes) || edge_uses(no),
                        _ => false,
                    },
                    "recurrent record address cannot cross an SSA edge without a lifetime proof",
                )?;
            }
            for (block, body) in function.blocks.iter().enumerate() {
                for (order, (value, op)) in body.ops.iter().enumerate() {
                    let Op::Load(local) = op else {
                        continue;
                    };
                    let Some(&(store, store_order)) = local_stores.get(local) else {
                        continue;
                    };
                    let load = BlockId(block);
                    require(
                        if load == store {
                            order > store_order
                        } else {
                            dominates[block].contains(&store)
                        },
                        "a previous recurrent record instance may be live at this load",
                    )?;
                    let (_, def_order) = defs[value.0].unwrap();
                    debug_assert_eq!(def_order, order + 1);
                    for body in &function.blocks {
                        if body
                            .ops
                            .iter()
                            .any(|(_, op)| matches!(op, Op::Store(_, source) if source == value))
                        {
                            return Err(Diagnostic::new(
                                "E1607 RecordLiveAcrossIteration",
                                Span(0),
                                "recurrent record copied into another alias without a lifetime proof",
                            ));
                        }
                        let edge_uses = |edge: &Edge| edge.args.contains(value);
                        require(
                            !match body.end.as_ref().unwrap() {
                                Term::Jump(edge) => edge_uses(edge),
                                Term::If(_, yes, no) => edge_uses(yes) || edge_uses(no),
                                _ => false,
                            },
                            "recurrent record alias cannot cross an SSA edge without a lifetime proof",
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn remove_unused_string_keys(
    function: &mut Function,
    earlier: &[Function],
    language: Language,
    records: &[hir::Record],
) -> Result<bool, Diagnostic> {
    let captures = function.blocks.iter().enumerate().filter_map(|(index, block)| {
        match &block.end {
            Some(Term::Try { operation: Fallible::DictStringKey(..), success, .. }) =>
                Some((BlockId(index), *success)),
            _ => None,
        }
    }).collect::<Vec<_>>();
    if captures.is_empty() {
        return Ok(false);
    }
    let mut uses = vec![0_u32; function.values.len()];
    let mut local_reads = BTreeSet::new();
    let mut count = |ids: &[ValueId]| {
        for id in ids { uses[id.0] = uses[id.0].saturating_add(1); }
    };
    for block in &function.blocks {
        for (_, op) in &block.ops {
            if let Op::Load(local) = op {
                local_reads.insert(*local);
            }
            count(&op_type(function, records, op)?.1);
        }
        match block.end.as_ref().unwrap() {
            Term::Jump(edge) => count(&edge.args),
            Term::If(value, yes, no) => {
                count(&[*value]);
                count(&yes.args);
                count(&no.args);
            }
            Term::Return(value) => count(&[*value]),
            Term::Throw { message, .. } => {
                if let Some(value) = message { count(&[*value]); }
            }
            Term::Propagate { status, site } => count(&[*status, *site]),
            Term::Try { operation, success, .. } => {
                let result = &function.values[function.blocks[success.0].params[0].0];
                count(&try_type(function, earlier, language, records, operation, result)?);
            }
        }
    }
    let mut changed = false;
    for (site, success) in captures {
        let block = &mut function.blocks[success.0];
        let value = block.params[0];
        if uses[value.0] == 1
            && let Some((_, Op::Store(local, source))) = block.ops.first()
            && *source == value && !local_reads.contains(local)
        {
            block.params.clear();
            block.ops[0].1 = Op::Const(Constant::None);
            block.ops.insert(0, (value, Op::String(string::StringLiteral::new(""))));
            function.blocks[site.0].end = Some(Term::Jump(Edge { target: success, args: vec![] }));
            changed = true;
        }
    }
    if changed {
        function.revision += 1;
        function.facts.revision = function.revision;
        for proof in &mut function.facts.integer {
            proof.revision = function.revision;
        }
    }
    Ok(changed)
}

fn record_field_modes(
    records: &[hir::Record],
) -> Result<Vec<BTreeMap<usize, record_lists::Mode>>, Diagnostic> {
    const MAX_LOCAL_FIELD_DEPTH: usize = 32;
    let mut modes = Vec::with_capacity(records.len());
    let mut depths = Vec::with_capacity(records.len());
    for (parent, record) in records.iter().enumerate() {
        require(
            record.params.iter().all(|ty| {
                let ty = ty.optional_payload().unwrap_or(ty);
                ty.scalar() || *ty == Ty::Str || matches!(ty, Ty::Record(child) if *child < parent)
                    || (ty.container_field_layout().is_some()
                        && storage_record_class(ty).is_none_or(|child| child < parent))
            }),
            "invalid native record constructor parameter",
        )?;
        let mut field_modes = BTreeMap::new();
        let mut depth = 0;
        for (slot, (_, ty)) in record.fields.iter().enumerate() {
            let ty = ty.optional_payload().unwrap_or(ty);
            if let Ty::Record(child) = ty {
                require(*child < parent, "record reference field must target an earlier exact class")?;
                field_modes.insert(slot, record_lists::Mode::Shared);
                depth = depth.max(depths[*child] + 1);
            } else if *ty == Ty::Str || ty.container_field_layout().is_some() {
                field_modes.insert(slot, record_lists::Mode::Shared);
                if let Some(child) = storage_record_class(ty) {
                    require(child < parent, "container field must target an earlier exact element class")?;
                    // The descriptor and its exact element cleanup both run on the final release path.
                    depth = depth.max(depths[child] + if ty.nested_element().is_some() { 3 } else { 2 });
                } else {
                    depth = depth.max(if ty.nested_element().is_some() { 2 } else { 1 });
                }
            } else {
                require(ty.scalar(), "invalid native record field")?;
            }
        }
        let mut initialized = BTreeSet::new();
        for (index, initial) in &record.initializers {
            let declared = record
                .fields
                .get(*index)
                .ok_or_else(|| invalid("initializer outside native layout"))?;
            let actual = match initial {
                hir::FieldInit::Param(index) => record
                    .params
                    .get(*index)
                    .ok_or_else(|| invalid("invalid constructor parameter"))?
                    .clone(),
                hir::FieldInit::Constant(constant) => constant.ty(),
                hir::FieldInit::String(_) => Ty::Str,
            };
            require(
                (declared.1 == actual || hir::optional_accepts(&declared.1, &actual))
                    && initialized.insert(*index),
                "invalid or duplicate field initialization",
            )?;
        }
        require(
            initialized.len() == record.fields.len(),
            "record is not fully initialized",
        )?;
        if depth > MAX_LOCAL_FIELD_DEPTH {
            return Err(Diagnostic::new("E1710 RecordFieldLifetimePending", Span(0),
                format!("record {} exceeds the local reference field depth limit of {MAX_LOCAL_FIELD_DEPTH}", record.name)));
        }
        modes.push(field_modes);
        depths.push(depth);
    }
    Ok(modes)
}

fn verify_infallible_field_initializations(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    records: &[hir::Record],
    field_modes: &[BTreeMap<usize, record_lists::Mode>],
    shared_count_ceiling: u64,
) -> Result<BTreeMap<PlaceId, InfallibleFieldInitialization>, Diagnostic> {
    let mut initializations = BTreeMap::new();
    let (_, live_in) = memory::reference_liveness(function, reachable);
    for &block in reachable {
        let Some(Term::Try { operation: Fallible::Record(place, args), success, .. }) = &function.blocks[block.0].end
        else { continue };
        let class = function.records[place.0];
        let fields = &field_modes[class];
        if fields.is_empty() || function.memory.stack_field_places.contains(place) {
            continue;
        }
        let owner = OwnerSlot::Constructor(*place);
        let cleanup = function.memory.cleanups.get(&block)
            .ok_or_else(|| invalid("record allocation is missing its failure cleanup"))?;
        require(
            function.memory.owner_slots.contains(&owner) && function.memory.shared_slots.contains(&owner)
                && !function.memory.out_places.contains(place)
                && (function.memory.recycled.contains(&owner) || !cleanup.owners.contains(&owner))
                && cleanup.transfer.is_none(),
            "reference field initialization must publish a complete shared record only after allocation",
        )?;
        let record = &records[class];
        let mut retains = BTreeMap::new();
        let mut prepared_strings = BTreeMap::new();
        let mut moved_strings = BTreeMap::new();
        let mut moved_returned_owners = BTreeMap::new();
        for (field, init) in &record.initializers {
            let Some(mode) = fields.get(field) else { continue };
            let ty = &record.fields[*field].1;
            if ty.string_storage() {
                if let hir::FieldInit::Param(param) = init {
                    require(args.get(*param).and_then(|arg| function.values.get(arg.0))
                        .is_some_and(|input| input == ty || hir::optional_accepts(ty, input))
                        && prepared_strings.insert(*field, *param).is_none(), "invalid string field preparation")?;
                    let value = args[*param];
                    if *ty == Ty::Str && args.iter().filter(|&&arg| arg == value).count() == 1
                        && record.initializers.iter().filter(|(_, init)| {
                            matches!(init, hir::FieldInit::Param(index) if index == param)
                        }).count() == 1
                        && !live_in[success.0].values.contains(&value)
                        && let Some(site) = memory::fresh_field_string(function, reachable, &function.memory, block, value)
                    {
                        moved_strings.insert(*field, site);
                    }
                } else {
                    require(matches!(init, hir::FieldInit::String(_)
                        | hir::FieldInit::Constant(Constant::None)), "invalid static string field initializer")?;
                }
                continue;
            }
            if matches!(init, hir::FieldInit::Constant(Constant::None)) && ty.optional_payload().is_some() {
                continue;
            }
            let hir::FieldInit::Param(param) = init else {
                return Err(invalid("reference field initializer must use a previously evaluated argument"));
            };
            let input = args.get(*param).and_then(|arg| function.values.get(arg.0));
            if input == Some(&Ty::None) && ty.optional_payload().is_some() {
                continue;
            }
            require(
                *mode == record_lists::Mode::Shared
                    && input.is_some_and(|input| input == ty || hir::optional_accepts(ty, input))
                    && retains.insert(*field, *param).is_none(),
                "invalid reference field preparation",
            )?;
        }
        let mut moves = BTreeMap::new();
        let mut predecessors = reachable.iter().filter(|id| {
            memory::successors(function, **id).any(|next| next == block)
        });
        let published = &function.blocks[success.0];
        let mut incoming = predecessors.clone();
        if let (Some(&source), None) = (incoming.next(), incoming.next())
            && let Some(Term::Try { operation: Fallible::OptionalValue(..)
                | Fallible::ListNew(..) | Fallible::DictNew(..), success: ready, .. }) =
                function.blocks[source.0].end
            && ready == block
        {
            let prep = &function.blocks[block.0];
            let value = prep.params[0];
            let slot = OwnerSlot::Returned(source);
            let optional = matches!(function.values[value.0].optional_payload(), Some(Ty::Record(_)));
            let container = !function.memory.moved_container_replacements.is_empty()
                && (function.memory.list_owners.contains(&slot) || function.memory.dict_owners.contains(&slot))
                && function.values[value.0].container_field_layout().is_some();
            if (optional || container)
                && function.memory.owner_slots.contains(&slot) && function.memory.shared_slots.contains(&slot)
                && !function.memory.recycled.contains(&slot) && cleanup.owners.contains(&slot)
                && args.iter().filter(|&&argument| argument == value).count() == 1
                && !live_in[success.0].values.contains(&value)
                && prep.ops.iter().all(|(_, op)| matches!(op, Op::Load(..) | Op::Const(..) | Op::String(..)))
            {
                let mut destinations = retains.iter().filter(|&(_, &param)| args[param] == value);
                if let (Some((&field, _)), None) = (destinations.next(), destinations.next()) {
                    moved_returned_owners.insert(field, source);
                    retains.remove(&field);
                }
            }
        }
        let consumes_parent = function.memory.shared_record_list_moves.get(success) == Some(place)
            || matches!(&published.end, Some(Term::Return(value)) if *value == published.params[0]);
        if consumes_parent && !function.memory.stable_field_storage
            && let (Some(&prior), None) = (predecessors.next(), predecessors.next())
            && let Some(Term::Try { operation: Fallible::Record(child, _), success: ready, .. }) =
                &function.blocks[prior.0].end
            && *ready == block
        {
            let prepare = &function.blocks[block.0];
            let value = prepare.params[0];
            let owner = OwnerSlot::Constructor(*child);
            // A single initialization can consume the fresh child's
            // obligation after the parent allocation succeeds.
            if function.memory.shared_slots.contains(&owner)
                && (cleanup.owners.contains(&owner) || function.memory.recycled.contains(&owner))
                && args.iter().filter(|&&arg| arg == value).count() == 1
                && !live_in[success.0].values.contains(&value)
                && prepare.ops.iter().all(|(_, op)| !memory::reference_inputs(op).contains(&Some(value))
                    && !matches!(op, Op::Record(_, args) | Op::Aggregate(args) if args.contains(&value)))
            {
                let mut fields = retains.iter().filter(|&(_, &param)| args[param] == value);
                if let (Some((&field, _)), None) = (fields.next(), fields.next()) {
                    moves.insert(field, *child);
                    retains.remove(&field);
                }
            }
        }
        require(initializations.insert(*place, InfallibleFieldInitialization {
            retains, moves, prepared_strings, moved_strings, moved_returned_owners, shared_count_ceiling,
        }).is_none(),
            "multiple reference field initializations for one allocation place")?;
    }
    Ok(initializations)
}

pub(super) fn freeze(
    language: Language,
    functions: Vec<Function>,
    records: Vec<hir::Record>,
    entry: Function,
) -> Result<VerifiedMir, Diagnostic> {
    freeze_with_exports(language, functions, records, entry, &[])
}

pub(super) fn freeze_with_exports(
    language: Language,
    mut functions: Vec<Function>,
    records: Vec<hir::Record>,
    mut entry: Function,
    exports: &[usize],
) -> Result<VerifiedMir, Diagnostic> {
    let field_modes = record_field_modes(&records)?;
    let mut field_classes = field_record_classes(&records);
    let nested = nested_container_types(functions.iter().chain(std::iter::once(&entry)))
        .collect::<Vec<_>>();
    let optional = optional_payloads(functions.iter().chain(std::iter::once(&entry))).cloned()
        .collect::<Vec<_>>();
    field_classes.extend(nested.iter().filter_map(storage_record_class));
    field_classes.extend(optional.iter().filter_map(|ty| match ty {
        Ty::Record(class) => Some(*class), _ => storage_record_class(ty)
    }));
    let field_containers = records.iter().flat_map(|record| &record.fields)
        .map(|(_, ty)| ty)
        .map(|ty| ty.optional_payload().unwrap_or(ty))
        .cloned()
        .chain(nested)
        .chain(optional)
        .filter(|ty| ty.container_field_layout().is_some())
        .fold(Vec::new(), |mut types, ty| {
            if !types.contains(&ty) {
                types.push(ty);
            }
            types
        });
    if !field_classes.is_empty() {
        require(
            entry.params.is_empty(),
            "reference field ownership requires a closed scalar entry point without parameters",
        )?;
    }
    let mut reachable = Vec::new();
    for index in 0..functions.len() {
        let (earlier, pending) = functions.split_at_mut(index);
        let mut blocks = verify_function(&mut pending[0], earlier, &records, language)?;
        if remove_unused_string_keys(&mut pending[0], earlier, language, &records)? {
            blocks = verify_function(&mut pending[0], earlier, &records, language)?;
        }
        reachable.push(blocks);
    }
    let mut entry_blocks = verify_function(&mut entry, &functions, &records, language)?;
    if remove_unused_string_keys(&mut entry, &functions, language, &records)? {
        entry_blocks = verify_function(&mut entry, &functions, &records, language)?;
    }
    reachable.push(entry_blocks);
    let record_list_modes = record_lists::select(&functions, &entry, &field_classes);
    let mut shared = BTreeSet::<usize>::new();
    loop {
        let mut demands = BTreeSet::<usize>::new();
        for index in 0..functions.len() {
            let (earlier, pending) = functions.split_at_mut(index);
            pending[0].memory = memory::plan(
                &pending[0],
                earlier,
                &reachable[index],
                shared.contains(&index),
                &record_list_modes,
                &field_classes,
                &field_containers,
                &records,
            )?;
            demands.extend(&pending[0].memory.shared_targets);
        }
        entry.memory = memory::plan(&entry, &functions, &reachable[functions.len()], false, &record_list_modes,
            &field_classes, &field_containers, &records)?;
        demands.extend(&entry.memory.shared_targets);
        if demands.is_empty() {
            break;
        }
        let previous = shared.len();
        shared.extend(demands);
        require(
            shared.len() > previous,
            "unresolved native shared return ABI",
        )?;
    }
    // Calls were checked against earlier declared functions. Codegen gives
    // each function internal linkage and main calls the parameterless entry.
    let counts = functions
        .iter()
        .chain(std::iter::once(&entry))
        .map(|function| function.memory.shared_slots.len() as u64);
    let shared_count_ceiling = shared_count_bound(counts)
        .ok_or_else(|| invalid("shared reference count cannot be bounded"))?;
    for (index, function) in functions.iter().enumerate() {
        require(record_lists::calls_agree(function, &functions[..index], &reachable[index]),
            "record container management mode disagrees at a call boundary")?;
        memory::verify_memory_plan(function, &functions[..index], &reachable[index],
            &field_classes, &field_containers, &records)?;
    }
    require(record_lists::calls_agree(&entry, &functions, &reachable[functions.len()]),
        "record container management mode disagrees at a call boundary")?;
    memory::verify_memory_plan(&entry, &functions, &reachable[functions.len()],
        &field_classes, &field_containers, &records)?;
    if !field_classes.is_empty() {
        for (function, blocks) in functions.iter_mut().chain(std::iter::once(&mut entry)).zip(&reachable) {
            function.memory.infallible_field_initializations =
                verify_infallible_field_initializations(function, blocks, &records, &field_modes, shared_count_ceiling)?;
        }
    }
    let mut key_errors: Vec<(bool, bool)> = Vec::new();
    let mut explicit_messages = Vec::new();
    for (function, blocks) in functions
        .iter_mut()
        .chain(std::iter::once(&mut entry))
        .zip(&reachable)
    {
        let has_key_error = |string: bool| blocks.iter().any(|id| match &function.blocks[id.0].end {
            Some(Term::Try {
                operation: Fallible::DictRead(dict, key),
                ..
            }) => matches!(function.values[dict.0], Ty::Dict(item) if item.string_key() == string)
                  && function.memory.fixed_dict_row(*dict, *key).is_none(),
            Some(Term::Try {
                operation: Fallible::DictDelete(dict, _),
                ..
            }) => matches!(function.values[dict.0], Ty::Dict(item) if item.string_key() == string),
            Some(Term::Try {
                operation: Fallible::Call(target, _),
                ..
            }) => if string { key_errors[*target].1 } else { key_errors[*target].0 },
            _ => false,
        });
        let (integer, string) = (has_key_error(false), has_key_error(true));
        function.key_error_payload = integer;
        function.string_key_error = string;
        key_errors.push((integer, string));
        function.explicit_error_message = blocks.iter().any(|id| match &function.blocks[id.0].end {
            Some(Term::Throw { fault: Fault::ValueMessage, .. }) => true,
            Some(Term::Try { operation: Fallible::Call(target, _), .. }) => explicit_messages[*target],
            _ => false,
        });
        explicit_messages.push(function.explicit_error_message);
        if function.local_exception_flow || !function.failure_targets.is_empty() {
            verify_exception_owners(function)?;
        }
    }
    let mut analysis = analysis::analyze(&mut functions, &mut entry, language, &reachable)?;
    string::select_representations(&mut functions, &mut entry, &reachable)?;
    let mut effects = Vec::new();
    for (function, blocks) in functions
        .iter_mut()
        .chain(std::iter::once(&mut entry))
        .zip(&reachable)
    {
        effects.push(analysis::summarize_effects(function, blocks, &effects));
    }
    let mut pending = vec![functions.len()];
    pending.extend_from_slice(exports);
    let mut live_functions = BTreeSet::new();
    let mut services = BTreeSet::new();
    while let Some(index) = pending.pop() {
        if !live_functions.insert(index) {
            continue;
        }
        let function = functions.get(index).unwrap_or(&entry);
        for block in &reachable[index] {
            if let Some(Term::Try { operation, .. }) = &function.blocks[block.0].end {
                match operation {
                    Fallible::Call(callee, _) => pending.push(*callee),
                    Fallible::Bridge(..) => {
                        services.insert(RuntimeService::CompatBridgeV1);
                    }
                    _ => {}
                }
            }
        }
    }
    for (index, function) in functions
        .iter_mut()
        .chain(std::iter::once(&mut entry))
        .enumerate()
    {
        if live_functions.contains(&index) {
            for block in &reachable[index] {
                if let Some(Term::Try {
                    operation: Fallible::Call(callee, _),
                    ..
                }) = &function.blocks[block.0].end
                    && !effects[*callee].may_fail
                {
                    analysis.eliminated_call_checks += 1;
                }
            }
        }
    }
    for (function, summary) in functions
        .iter_mut()
        .chain(std::iter::once(&mut entry))
        .zip(effects)
    {
        function.effects = summary;
    }
    let static_list_inputs =
        memory::static_element_inputs(&functions, &entry, &reachable, &live_functions);
    static_field_keys(&mut functions, &mut entry, &records, &reachable, &live_functions, &static_list_inputs);
    verify_caught_string_keys(&functions, &entry, &reachable)?;
    let (reference_list_layouts, packed_dict_values, static_dict_values) =
        list_layout::select(&functions, &entry, &reachable, &live_functions, &static_list_inputs, exports);
    require(
        list_layout::boundaries_agree(&functions, &entry, &reachable, &live_functions, &reference_list_layouts),
        "inconsistent reference list layout across a value transfer",
    )?;
    Ok(VerifiedMir {
        language,
        functions,
        records,
        record_field_modes: field_modes,
        entry,
        services,
        live_functions,
        static_list_inputs,
        reference_list_layouts,
        packed_dict_values,
        static_dict_values,
        analysis,
    })
}

fn verify_caught_string_keys(
    functions: &[Function], entry: &Function, reachable: &[BTreeSet<BlockId>],
) -> Result<(), Diagnostic> {
    let mut dynamic_errors = Vec::new();
    for (function, blocks) in functions.iter().chain(std::iter::once(entry)).zip(reachable) {
        let literals: BTreeSet<_> = blocks.iter().flat_map(|block| &function.blocks[block.0].ops)
            .filter_map(|(value, op)| matches!(op, Op::String(_)).then_some(*value)).collect();
        let owned_keys: BTreeMap<_, _> = blocks.iter().filter_map(|&block| {
            let Some(Term::Try { operation: Fallible::StringConcat(..), success, .. }) =
                function.blocks[block.0].end.as_ref() else { return None };
            let next = &function.blocks[success.0];
            (next.ops.is_empty() && function.memory.owner_slots.contains(&memory::OwnerSlot::Returned(block)))
                .then_some((*success, next.params[0]))
        }).collect();
        let mut dynamic = false;
        for &block in blocks {
            let Some(Term::Try { operation, .. }) = &function.blocks[block.0].end else { continue };
            let needs_owner = match operation {
                Fallible::Call(target, _) => dynamic_errors[*target],
                Fallible::DictRead(dict, key) if matches!(function.values[dict.0], Ty::Dict(item) if item.string_key()) =>
                    function.memory.fixed_dict_row(*dict, *key).is_none()
                    && !literals.contains(key)
                    && owned_keys.get(&block) != Some(key)
                    && !function.memory.borrowed_field_keys.get(&block)
                        .is_some_and(|(source, _, _)| function.memory.static_field_keys.contains(source)),
                Fallible::DictDelete(dict, key) if matches!(function.values[dict.0], Ty::Dict(item) if item.string_key()) =>
                    !literals.contains(key),
                _ => false,
            };
            require(!(needs_owner && function.failure_targets.contains_key(&block)),
                "local handling of a nonstatic string KeyError requires an independent original key")?;
            dynamic |= needs_owner;
        }
        dynamic_errors.push(dynamic);
    }
    Ok(())
}

fn static_field_keys(functions: &mut [Function], entry: &mut Function, records: &[hir::Record],
    reachable: &[BTreeSet<BlockId>], live: &BTreeSet<usize>, static_inputs: &[BTreeSet<ValueId>])
{
    let mut fields: BTreeSet<_> = records.iter().enumerate().flat_map(|(class, record)| record.fields.iter()
        .enumerate().filter_map(move |(field, (_, ty))| (*ty == Ty::Str).then_some((class, field)))).collect();
    for (index, function) in functions.iter().chain(std::iter::once(&*entry)).enumerate() {
        if !live.contains(&index) { continue; }
        for &id in &reachable[index] {
            let Some(Term::Try { operation, .. }) = &function.blocks[id.0].end else { continue; };
            match operation {
                Fallible::Record(place, args) => {
                    let class = function.records[place.0];
                    for (field, init) in &records[class].initializers {
                        if matches!(init, hir::FieldInit::Param(param) if !static_inputs[index].contains(&args[*param])) {
                            fields.remove(&(class, *field));
                        }
                    }
                }
                Fallible::StringFieldWrite(parent, field, value) if !static_inputs[index].contains(value) => {
                    let Ty::Record(class) = function.values[parent.0] else { unreachable!() };
                    fields.remove(&(class, *field));
                }
                _ => {}
            }
        }
    }
    // Internal calls and exact field types were already verified. No external
    // entry can construct a parent or change a field behind the analysis.
    for function in functions.iter_mut().chain(std::iter::once(entry)) {
        function.memory.static_field_keys = function.memory.borrowed_field_keys.values()
            .filter_map(|&(source, parent, field)| {
                let Ty::Record(class) = function.values[parent.0] else { return None; };
                fields.contains(&(class, field)).then_some(source)
            }).collect();
    }
}

fn shared_count_bound(mut slots: impl Iterator<Item = u64>) -> Option<u64> {
    // The closed acyclic call graph has at most one activation per function.
    // Include a newly allocated record before publishing its frame owner and
    // one outstanding retain or returned token before publishing its owner.
    // A shared result leaves the callee only after cleanup and is published
    // before the caller executes another operation. Both frames' slots are
    // included, and an out-of-slot result cannot overlap another transition.
    const TRANSIENT_OWNERS_PER_FRAME: u64 = 2;
    const ADDRESSABLE_ALIGNED_POINTER_CELLS: u64 = 1 << 61;
    let frame_owners = slots.try_fold(0u64, |bound, function| {
        bound.checked_add(function)?.checked_add(TRANSIENT_OWNERS_PER_FRAME)
    })?;
    if frame_owners >= i64::MAX as u64 {
        return None;
    }
    // Field and container owners occupy distinct aligned pointer cells.
    frame_owners.checked_add(ADDRESSABLE_ALIGNED_POINTER_CELLS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_record_return_checks_cleanup_reuse_and_transfer() {
        let source = "class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
def choose(flag: int) -> Item:
    try:
        return Item(1)
    finally:
        if flag != 0:
            return Item(2)
print(choose(int(input())).value)
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let mut plan = crate::mir::lower(crate::analyze(source, "finally_owner.py", options).unwrap()).unwrap();
        let function = &mut plan.functions[0];
        let blocks = verify_function(function, &[], &plan.records, Language::Native).unwrap();
        verify_exception_owners(function).unwrap();
        let (exit, selected, abandoned) = function.memory.cleanups.iter().find_map(|(id, cleanup)| {
            let selected = cleanup.transfer?;
            let abandoned = cleanup.owners.iter().copied().find(|owner| *owner != selected)?;
            Some((*id, selected, abandoned))
        }).expect("replacement return carries both acquisition slots");
        function.memory.cleanups.get_mut(&exit).unwrap().owners.remove(&abandoned);
        assert!(verify_exception_owners(function).is_err());
        function.memory.cleanups.get_mut(&exit).unwrap().owners.insert(abandoned);
        function.memory.recycled.insert(abandoned);
        assert!(verify_exception_owners(function).is_err());
        function.memory.recycled.remove(&abandoned);
        function.memory.cleanups.get_mut(&exit).unwrap().transfer = Some(abandoned);
        assert!(memory::verify_cleanups(function, &[], &blocks).is_err());
        function.memory.cleanups.get_mut(&exit).unwrap().transfer = Some(selected);
        assert!(memory::verify_cleanups(function, &[], &blocks).is_ok());
    }

    fn reference_field_declarations() -> hir::Program {
        let source = "class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Peer:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    left: Child
    right: Child
    def __init__(self, child: Child) -> None:
        self.left = child
        self.right = child
class Root:
    parent: Parent
    def __init__(self, parent: Parent) -> None:
        self.parent = parent
";
        crate::analyze(source, "fields.py", crate::CompileOptions {
            language: Language::Native,
            bridge_probe: false,
        }).unwrap()
    }

    #[test]
    fn record_field_plan_is_per_class_and_field() {
        use record_lists::Mode::Shared;
        let program = reference_field_declarations();
        assert_eq!(program.records[2].fields[0].1, Ty::Record(0));
        assert_eq!(program.records[3].fields[0].1, Ty::Record(2));
        let modes = record_field_modes(&program.records).unwrap();
        assert!(modes[0].is_empty());
        assert!(modes[1].is_empty());
        assert_eq!(modes[2], BTreeMap::from([(0, Shared), (1, Shared)]));
        assert_eq!(modes[3], BTreeMap::from([(0, Shared)]));
        crate::mir::lower(program).unwrap();
    }

    #[test]
    fn record_field_plan_rejects_wrong_exact_class_and_missing_initializer() {
        let mut program = reference_field_declarations();
        program.records[2].params[0] = Ty::Record(1);
        let error = record_field_modes(&program.records).unwrap_err();
        assert_eq!(error.code, "E1610 InvalidMir");
        assert!(error.message.contains("field initialization"));

        program.records[2].params[0] = Ty::Record(0);
        program.records[2].initializers.pop();
        let error = record_field_modes(&program.records).unwrap_err();
        assert_eq!(error.code, "E1610 InvalidMir");
        assert!(error.message.contains("fully initialized"));
    }

    #[test]
    fn record_field_plan_rejects_forged_self_forward_and_missing_class() {
        let mut program = reference_field_declarations();
        for target in [2, 3, usize::MAX] {
            program.records[2].fields[0].1 = Ty::Record(target);
            let error = record_field_modes(&program.records).unwrap_err();
            assert_eq!(error.code, "E1610 InvalidMir");
            assert!(error.message.contains("earlier exact class"));
        }
    }

    #[test]
    fn composite_container_rejects_an_untyped_storage_mode() {
        let mut program = reference_field_declarations();
        program.entry.locals.push(Ty::Dict(DictValue::StrRecord(2)));
        let mut verified = crate::mir::lower(program).unwrap();
        let reachable = verify_function(&mut verified.entry, &[], &verified.records, Language::Native).unwrap();
        let classes = field_record_classes(&verified.records);
        verified.entry.memory.record_list_modes.insert(2, record_lists::Mode::Borrowed);
        let error = memory::verify_local_field_owners(&verified.entry, &[], &reachable, &classes, &verified.records).unwrap_err();
        assert_eq!(error.code, "E1610 InvalidMir");
        assert!(error.message.contains("shared container ownership"));
    }

    #[test]
    fn reference_field_source_requires_exact_classes_and_builds_local_owners() {
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Peer:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
";
        let wrong_class = format!("{source}parent = Parent(Peer(1))\n");
        let error = crate::analyze(&wrong_class, "fields.py", options).unwrap_err();
        assert_eq!(error.code, "E1605 RepresentationConflict");
        let construction = format!("{source}parent = Parent(Child(1))\nsaved = parent.child\n");
        let program = crate::analyze(&construction, "fields.py", options).unwrap();
        let mut verified = crate::mir::lower(program).unwrap();
        let owners = &mut verified.entry.memory.shared_slots;
        assert!(owners.contains(&memory::OwnerSlot::Constructor(PlaceId(0))));
        assert!(owners.contains(&memory::OwnerSlot::Constructor(PlaceId(1))));
        let read = *owners.iter().find(|owner| matches!(owner, memory::OwnerSlot::Loaded(_))).unwrap();
        assert!(owners.remove(&read));
        let reachable = (0..verified.entry.blocks.len()).map(BlockId).collect();
        let classes = field_record_classes(&verified.records);
        let error = memory::verify_local_field_owners(&verified.entry, &[], &reachable, &classes, &verified.records).unwrap_err();
        assert_eq!(error.code, "E1610 InvalidMir");
        assert!(error.message.contains("frame-owned shared reference"));

        let self_reference = "class Parent:\n    child: Parent\n    def __init__(self, child: Parent) -> None:\n        self.child = child\n";
        let error = crate::analyze(self_reference, "fields.py", options).unwrap_err();
        assert!(error.message.contains("supported exact type"));
    }

    #[test]
    fn compound_iteration_requires_verified_pin_expiry() {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
items: list[Parent] = []
for i in range(3):
    current = Parent(Child(i))
    items.append(current)
print(items[0].child.value)
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let program = crate::analyze(source, "compound-loop.py", options).unwrap();
        let mut verified = crate::mir::lower(program).unwrap();
        let entry = &mut verified.entry;
        let reachable = verify_function(entry, &[], &verified.records, Language::Native).unwrap();
        let classes = field_record_classes(&verified.records);
        assert!(entry.memory.recycled.iter().any(|slot| matches!(slot, OwnerSlot::Constructor(_))));
        assert!(!entry.memory.field_iteration_drops.is_empty());
        entry.memory.field_iteration_drops.clear();
        let error = memory::verify_local_field_owners(entry, &[], &reachable, &classes, &verified.records).unwrap_err();
        assert_eq!(error.code, "E1610 InvalidMir");
        assert!(error.message.contains("independent lifetimes"));
    }

    #[test]
    fn local_record_field_plan_proves_repeated_reads_and_owned_results() {
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
";
        for body in [
            "parent = Parent(Child(1))\nfor i in range(2):\n    print(parent.child.value)\n",
            "def extract(parent: Parent) -> Child:\n    return parent.child\n\
parent = Parent(Child(1))\nfor i in range(2):\n    print(extract(parent).value)\n",
        ] {
            let program = crate::analyze(&format!("{source}{body}"), "fields.py", options).unwrap();
            let mut verified = crate::mir::lower(program).unwrap();
            let entry = &mut verified.entry;
            let blocks = verify_function(entry, &verified.functions, &verified.records, Language::Native).unwrap();
            let classes = field_record_classes(&verified.records);
            if entry.memory.stable_field_storage {
                assert!(!entry.memory.borrowed_field_reads.is_empty());
                entry.memory.borrowed_field_reads.clear();
            } else {
                assert!(!entry.memory.field_iteration_drops.is_empty());
                entry.memory.field_iteration_drops.clear();
            }
            let error = memory::verify_local_field_owners(entry, &verified.functions, &blocks, &classes, &verified.records).unwrap_err();
            assert_eq!(error.code, "E1610 InvalidMir");
        }
    }

    #[test]
    fn compound_stack_slots_require_the_previous_generation_to_be_dead() {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let local = format!("{source}for i in range(3):\n    parent = Parent(Child(i))\n    print(parent.child.value)\n");
        let plan = crate::mir::lower(crate::analyze(&local, "stack.py", options).unwrap()).unwrap();
        assert_eq!(plan.entry.memory.stack_field_places.len(), 2);
        let overlap = format!("{source}before = Parent(Child(10))\nfor i in range(3):\n    after = Parent(Child(i))\n    print(before.child.value)\n    before = after\n");
        let mut plan = crate::mir::lower(crate::analyze(&overlap, "overlap.py", options).unwrap()).unwrap();
        assert!(plan.entry.memory.stack_field_places.is_empty());
        let blocks = verify_function(&mut plan.entry, &[], &plan.records, Language::Native).unwrap();
        plan.entry.memory.stack_field_places.insert(PlaceId(2));
        let classes = field_record_classes(&plan.records);
        let problem = memory::verify_local_field_owners(&plan.entry, &[], &blocks, &classes, &plan.records).unwrap_err();
        assert!(problem.message.contains("lacks a lifetime proof"));
    }

    #[test]
    fn fixed_record_collections_require_dead_prior_slots_and_unchanged_literals() {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let lower = |body| crate::mir::lower(
            crate::analyze(&format!("{source}{body}"), "collections.py", options).unwrap()).unwrap();
        let fixed = lower("\
for i in range(3):
    child = Child(i)
    parent = Parent(child)
    values: list[Child] = [child]
    numeric: dict[int, Child] = {1: child}
    names: dict[str, Child] = {\"child\": child}
    print(values[0] is numeric[1] and names[\"child\"] is parent.child)
");
        assert_eq!(fixed.entry.memory.stack_field_collections.len(), 3);
        assert_eq!(fixed.entry.memory.stack_field_places.len(), 2);
        let overlap = "\
first = Child(10)
previous: list[Child] = [first]
for i in range(3):
    child = Child(i)
    parent = Parent(child)
    current: list[Child] = [parent.child]
    print(previous[0].value)
    previous = current
";
        let mut plan = lower(overlap);
        assert!(plan.entry.memory.stack_field_collections.is_empty());
        let blocks = verify_function(&mut plan.entry, &[], &plan.records, Language::Native).unwrap();
        let site = plan.entry.blocks.iter().position(|block| matches!(&block.end,
            Some(Term::Try { operation: Fallible::ListNew(..), .. }))).unwrap();
        plan.entry.memory.stack_field_collections.insert(BlockId(site));
        let classes = field_record_classes(&plan.records);
        assert!(memory::verify_local_field_owners(&plan.entry, &[], &blocks, &classes, &plan.records).is_err());
    }

    #[test]
    fn compound_list_moves_require_a_fresh_constructor_owner() {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
values: list[Parent] = []
values.append(Parent(Child(1)))
values[0] = Parent(Child(2))
print(values[0].child.value)
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let mut plan = crate::mir::lower(crate::analyze(source, "list_moves.py", options).unwrap()).unwrap();
        assert_eq!(plan.entry.memory.shared_record_list_moves.len(), 2);
        let blocks = verify_function(&mut plan.entry, &[], &plan.records, Language::Native).unwrap();
        plan.entry.memory.shared_record_list_moves.clear();
        let error = memory::verify_cleanups(&plan.entry, &[], &blocks).unwrap_err();
        assert_eq!(error.code, "E1610 InvalidMir");
    }

    #[test]
    fn borrowed_return_local_requires_the_original_owner_through_every_use() {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
def create(value: int) -> Parent:
    return Parent(Child(value))
def identity(parent: Parent) -> Parent:
    return parent
def get_child(parent: Parent) -> Child:
    return parent.child
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let lower = |body| crate::mir::lower(
            crate::analyze(&format!("{source}{body}"), "alias.py", options).unwrap()).unwrap();
        let safe = lower("\
for i in range(3):
    original = create(i)
    alias = identity(original)
    child = get_child(alias)
    print(child.value)
");
        assert_eq!(safe.entry.memory.borrowed_field_locals.len(), 1);
        let rebind = lower("\
for i in range(3):
    original = create(i)
    alias = identity(original)
    original = create(i + 1)
    child = get_child(alias)
    print(child.value)
");
        assert!(rebind.entry.memory.borrowed_field_locals.is_empty());
    }

    fn field_return_program() -> VerifiedMir {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
def create(value: int) -> Parent:
    return Parent(Child(value))
def identity(parent: Parent) -> Parent:
    return parent
def extract(parent: Parent) -> Child:
    return parent.child
def relay() -> Child:
    return extract(identity(create(20)))
child = relay()
print(child.value)
";
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        crate::mir::lower(crate::analyze(source, "returns.py", options).unwrap()).unwrap()
    }

    #[test]
    fn field_return_moves_constructor_read_and_call_owners_and_borrows_exact_argument() {
        use memory::ReturnAbi;
        let verified = field_return_program();
        let [create, identity, extract, relay] = verified.functions.as_slice() else { panic!("test functions") };
        assert_eq!(identity.memory.result, ReturnAbi::BorrowedFromArg(0));
        assert!(identity.memory.owner_slots.is_empty());
        for body in [create, extract, relay] {
            assert_eq!(body.memory.result, ReturnAbi::SharedHeap);
            assert!(body.memory.out_places.is_empty() && body.memory.out_calls.is_empty());
        }
        let moved = |body: &Function| body.memory.cleanups.values().find_map(|row| row.transfer).unwrap();
        assert!(matches!(moved(create), OwnerSlot::Constructor(_)));
        assert!(matches!(moved(extract), OwnerSlot::Loaded(_)));
        assert!(matches!(moved(relay), OwnerSlot::Returned(_)));
    }

    #[test]
    fn field_return_verifier_rejects_wrong_abi_and_owner_publication() {
        let mut verified = field_return_program();
        let classes = field_record_classes(&verified.records);
        let (earlier, tail) = verified.functions.split_at_mut(2);
        let extract = &mut tail[0];
        extract.memory.result = memory::ReturnAbi::BorrowedFromArg(0);
        let blocks = (0..extract.blocks.len()).map(BlockId).collect();
        let error = memory::verify_local_field_owners(extract, earlier, &blocks, &classes, &verified.records).unwrap_err();
        assert!(error.message.contains("return ABI"));

        let mut verified = field_return_program();
        let entry = &mut verified.entry;
        let site = BlockId(entry.blocks.iter().position(|block| matches!(
            block.end, Some(Term::Try { operation: Fallible::Call(..), .. })
        )).unwrap());
        entry.memory.cleanups.get_mut(&site).unwrap().owners.insert(OwnerSlot::Returned(site));
        let blocks = (0..entry.blocks.len()).map(BlockId).collect();
        let error = memory::verify_local_field_owners(entry, &verified.functions, &blocks, &classes, &verified.records).unwrap_err();
        assert!(error.message.contains("only on success"));
    }

    #[test]
    fn shared_count_proof_rejects_a_counter_that_could_overflow() {
        assert_eq!(shared_count_bound([3, 9, 2].into_iter()), Some((1 << 61) + 20));
        assert!(shared_count_bound([i64::MAX as u64 - 3].into_iter()).is_some());
        assert!(shared_count_bound([i64::MAX as u64 - 2].into_iter()).is_none());
        assert!(shared_count_bound([u64::MAX, 1].into_iter()).is_none());
        assert!(shared_count_bound([u64::MAX - 2, 1].into_iter()).is_none());
    }

    #[test]
    fn constructor_proof_prepares_two_shared_obligations_and_excludes_unpublished_parent() {
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Pair:
    first: Child
    second: Child
    def __init__(self, child: Child) -> None:
        self.first = child
        self.second = child
pair = Pair(Child(4))
print(pair.first is pair.second)
";
        let program = crate::analyze(source, "init.py", crate::CompileOptions {
            language: Language::Native, bridge_probe: false,
        }).unwrap();
        let mut verified = crate::mir::lower(program).unwrap();
        let place = PlaceId(1);
        let plan = &verified.entry.memory.infallible_field_initializations[&place];
        assert_eq!(plan.retains, BTreeMap::from([(0, 0), (1, 0)]));
        let bound = shared_count_bound(std::iter::once(verified.entry.memory.shared_slots.len() as u64)).unwrap();
        assert_eq!(plan.shared_count_ceiling, bound);
        let site = verified.entry.blocks.iter().position(|block| matches!(
            &block.end, Some(Term::Try { operation: Fallible::Record(id, _), .. }) if *id == place
        )).unwrap();
        verified.entry.memory.cleanups.get_mut(&BlockId(site)).unwrap().owners.insert(OwnerSlot::Constructor(place));
        let reachable = (0..verified.entry.blocks.len()).map(BlockId).collect();
        let error = verify_infallible_field_initializations(
            &verified.entry, &reachable, &verified.records, &verified.record_field_modes, bound,
        ).unwrap_err();
        assert!(error.message.contains("publish a complete shared record only after allocation"));
    }

    #[test]
    fn field_count_proof_requires_acyclic_calls_and_a_parameterless_entry() {
        let options = crate::CompileOptions { language: Language::Native, bridge_probe: false };
        let source = "\
class Child:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
class Parent:
    child: Child
    def __init__(self, child: Child) -> None:
        self.child = child
def leaf() -> int:
    return 7
def caller() -> int:
    parent = Parent(Child(3))
    return leaf()
print(caller())
";
        let mut verified = crate::mir::lower(crate::analyze(source, "calls.py", options).unwrap()).unwrap();
        let call = verified.functions[1].blocks.iter_mut().find_map(|block| match &mut block.end {
            Some(Term::Try { operation: Fallible::Call(target, _), .. }) => Some(target),
            _ => None,
        }).unwrap();
        *call = 1;
        let error = freeze(verified.language, verified.functions, verified.records, verified.entry).unwrap_err();
        assert!(error.message.contains("non-recursive function"));

        let mut verified = crate::mir::lower(crate::analyze(source, "calls.py", options).unwrap()).unwrap();
        verified.entry.params.push(Ty::Int);
        verified.entry.locals.push(Ty::Int);
        let error = freeze(verified.language, verified.functions, verified.records, verified.entry).unwrap_err();
        assert!(error.message.contains("without parameters"));
    }
}

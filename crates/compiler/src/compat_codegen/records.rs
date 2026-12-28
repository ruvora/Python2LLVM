use super::*;
use crate::semantic_codegen as native;
use crate::semantic_ir::{
    Operation, ValueId,
    records::{Output, ProjectionValue, RecordFunction, RecordLayout},
};
use std::convert::Infallible;
mod reduction;

impl Generator {
    pub(super) fn record_entry(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        span: Span,
    ) -> Option<r::Stmt> {
        let name = node.name.as_str();
        let function = self.record_functions.functions.get(name)?;
        if function.offset != u32::from(node.start())
            || scope.qualname != name
            || !scope.freevars.is_empty()
        {
            return None;
        }
        let plan = self.record_functions.close(name)?;
        let layout = &self.record_functions.layouts[&function.layout];
        let probe = self.symbol("record_probe", function.offset);
        let probe_item = self.record_probe(&probe, function, layout, &plan.callees, span);
        let name = |name: &str| b::name(name, span);
        let binding = || field(name("record_boundary"), "0", span);
        let native_record = || field(field(name("record_boundary"), "1", span), "0", span);
        let native_output = || field(field(name("record_boundary"), "1", span), "1", span);
        let (output, boxes) = self.record_result(&function.output, native_output(), span);
        let mut success = vec![
            boundary_event(true, boxes, span),
            b::stmt(
                b::call(
                    &path("trace_native_region"),
                    vec![b::lit_str(&scope.qualname, span)],
                    span,
                ),
                span,
            ),
        ];
        success.push(b::stmt(
            b::expr(r::ExprKind::Ret(Some(result(output, span))), span),
            span,
        ));
        if !plan.writes.is_empty() {
            let values = (0..layout.fields.len())
                .map(|i| field(native_record(), &record_field(i), span))
                .collect();
            let writes = (0..layout.fields.len())
                .map(|index| b::lit_bool(plan.writes.contains(&index), span))
                .collect();
            let commit = b::method(
                name("heap"),
                "source_commit_record",
                vec![
                    binding(),
                    b::borrow(array(values, span), span),
                    b::borrow(array(writes, span), span),
                ],
                span,
            );
            success = vec![b::stmt(
                b::expr(r::ExprKind::If(commit, b::block(success, span), None), span),
                span,
            )];
        }
        let selected = b::call(
            &probe,
            vec![
                b::borrow(name("heap"), span),
                name("environment"),
                b::borrow(name("arguments"), span),
            ],
            span,
        );
        let branch = b::expr(
            r::ExprKind::Match(
                selected,
                vec![
                    protected::arm(
                        protected::variant("Some", Some("record_boundary"), span),
                        b::block_expr(success, None, span),
                        span,
                    ),
                    protected::arm(protected::variant("None", None, span), b::unit(span), span),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        );
        self.native_record_entries.push(probe_item);
        self.native_record_layouts.insert(function.layout.clone());
        self.native_record_functions.insert(node.name.to_string());
        self.native_record_functions.extend(plan.callees);
        Some(b::stmt(
            b::block_expr(
                vec![b::stmt(branch, span), boundary_event(false, 0, span)],
                None,
                span,
            ),
            span,
        ))
    }

    fn record_probe(
        &self,
        symbol: &str,
        function: &RecordFunction,
        layout: &RecordLayout,
        callees: &BTreeSet<String>,
        span: Span,
    ) -> Box<r::Item> {
        let name = |name: &str| b::name(name, span);
        let mut statements = Vec::new();
        if !callees.is_empty() {
            statements.push(b::binding(
                "globals",
                None,
                Some(b::try_expr(name("environment"), span)),
                span,
            ));
            let mut guard = b::method(
                name("heap"),
                "native_stack_available",
                vec![b::lit_int((callees.len() + 1) as i64, span)],
                span,
            );
            for callee in callees {
                let dependency = &self.record_functions.functions[callee];
                let expected = self.symbol("fn", dependency.offset);
                let check = b::method(
                    name("heap"),
                    "source_native_callee_is",
                    vec![
                        name("globals"),
                        b::lit_str(callee, span),
                        b::lit_str(&expected, span),
                        name(&expected),
                    ],
                    span,
                );
                guard = b::binary(r::BinOpKind::And, guard, check, span);
            }
            let decline = b::stmt(b::expr(r::ExprKind::Ret(Some(name("None"))), span), span);
            statements.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::expr(r::ExprKind::Unary(r::UnOp::Not, guard), span),
                        b::block(vec![decline], span),
                        None,
                    ),
                    span,
                ),
                span,
            ));
        }
        let receiver = b::try_expr(
            b::method(
                name("arguments"),
                "get",
                vec![b::lit_str(&function.receiver, span)],
                span,
            ),
            span,
        );
        let fields = layout
            .fields
            .iter()
            .map(|field| b::lit_str(field, span))
            .collect();
        statements.push(b::binding(
            "binding",
            None,
            Some(b::try_expr(
                b::method(
                    name("heap"),
                    "source_bind_record",
                    vec![receiver, b::borrow(array(fields, span), span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let native_fields: Vec<_> = (0..layout.fields.len()).map(record_field).collect();
        let record = struct_expression(
            &self.record_symbol(&function.layout),
            native_fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    (
                        field.as_str(),
                        b::method(
                            name("binding"),
                            "value",
                            vec![frames::unsigned(index as u32, span)],
                            span,
                        ),
                    )
                })
                .collect(),
            span,
        );
        let mut arguments = vec![record];
        arguments.extend(function.parameters.iter().map(|parameter| {
            b::try_expr(
                b::method(
                    name("heap"),
                    "source_exact_i64_argument",
                    vec![name("arguments"), b::lit_str(parameter, span)],
                    span,
                ),
                span,
            )
        }));
        let evaluated = b::try_expr(
            b::call(
                &self.symbol("record_kernel", function.offset),
                arguments,
                span,
            ),
            span,
        );
        statements.push(b::binding("evaluated", None, Some(evaluated), span));
        statements.push(tail(
            b::call(
                "Some",
                vec![tuple(vec![name("binding"), name("evaluated")], span)],
                span,
            ),
            span,
        ));
        let pair = tuple_type(
            vec![
                b::ty_path(&path("RecordBinding"), vec![], span),
                self.record_return_type(function, span),
            ],
            span,
        );
        b::function(
            symbol,
            vec![
                (
                    "heap".into(),
                    reference(b::ty_path(&path("Heap"), vec![], span), span),
                ),
                (
                    "environment".into(),
                    option(b::ty_path(&path("ObjectHandle"), vec![], span), span),
                ),
                (
                    "arguments".into(),
                    reference(b::ty_path(&path("BoundCall"), vec![], span), span),
                ),
            ],
            option(pair, span),
            b::block(statements, span),
            span,
        )
    }

    fn record_result(
        &self,
        output: &Output,
        value: Box<r::Expr>,
        span: Span,
    ) -> (Box<r::Expr>, u32) {
        match output {
            Output::Scalar(_) => (b::call(&path("Value::from"), vec![value], span), 1),
            Output::Projection(layout, values) => {
                let mut statements = vec![
                    b::binding("projection_values", None, Some(value), span),
                    b::binding(
                        "projection_dict",
                        None,
                        Some(b::try_expr(
                            b::method(b::name("heap", span), "dict", vec![], span),
                            span,
                        )),
                        span,
                    ),
                ];
                let mut index = 0;
                for (key, value) in layout.fields.iter().zip(values) {
                    let value = match value {
                        ProjectionValue::Integer(_) => {
                            let value =
                                field(b::name("projection_values", span), &index.to_string(), span);
                            index += 1;
                            b::call(&path("Value::from"), vec![value], span)
                        }
                        ProjectionValue::String(text) => {
                            b::call(&path("Value::from"), vec![b::lit_str(text, span)], span)
                        }
                        ProjectionValue::Bool(value) => {
                            b::call(&path("Value::Bool"), vec![b::lit_bool(*value, span)], span)
                        }
                        ProjectionValue::None => none(span),
                    };
                    statements.push(b::stmt(
                        b::try_expr(
                            b::method(
                                b::name("heap", span),
                                "dict_set",
                                vec![
                                    b::name("projection_dict", span),
                                    b::call(
                                        &path("Value::from"),
                                        vec![b::lit_str(key, span)],
                                        span,
                                    ),
                                    value,
                                ],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ));
                }
                (
                    b::block_expr(
                        statements,
                        Some(object(b::name("projection_dict", span), span)),
                        span,
                    ),
                    (values.len() * 2) as u32,
                )
            }
        }
    }

    fn record_symbol(&self, layout: &str) -> String {
        let index = self
            .record_functions
            .layouts
            .keys()
            .position(|name| name == layout)
            .expect("record layout");
        self.symbol("record", index as u32)
    }

    fn record_return_type(&self, function: &RecordFunction, span: Span) -> Box<r::Ty> {
        let output = match &function.output {
            Output::Scalar(_) => int_type(span),
            Output::Projection(_, fields) => tuple_type(
                fields
                    .iter()
                    .filter_map(|field| match field {
                        ProjectionValue::Integer(_) => Some(int_type(span)),
                        _ => None,
                    })
                    .collect(),
                span,
            ),
        };
        tuple_type(
            vec![
                b::ty_path(&self.record_symbol(&function.layout), vec![], span),
                output,
            ],
            span,
        )
    }

    pub(super) fn emit_native_record_functions(&mut self, items: &mut Vec<Box<r::Item>>) {
        items.append(&mut self.native_record_entries);
        let span = self.full_span();
        for layout in std::mem::take(&mut self.native_record_layouts) {
            let fields = (0..self.record_functions.layouts[&layout].fields.len())
                .map(|index| r::FieldDef {
                    attrs: Default::default(),
                    id: r::DUMMY_NODE_ID,
                    span,
                    vis: r::Visibility {
                        kind: r::VisibilityKind::Inherited,
                        span,
                    },
                    extras: None,
                    ident: Some(Ident::new(Symbol::intern(&record_field(index)), span)),
                    ty: int_type(span),
                    is_placeholder: false,
                })
                .collect::<Vec<_>>();
            items.push(b::item(
                r::ItemKind::Struct(
                    Ident::new(Symbol::intern(&self.record_symbol(&layout)), span),
                    r::Generics {
                        span,
                        ..Default::default()
                    },
                    r::VariantData::Struct {
                        fields: fields.into(),
                        recovered: r::Recovered::No,
                    },
                ),
                span,
            ));
        }
        for name in std::mem::take(&mut self.native_record_functions) {
            items.push(self.record_kernel(&self.record_functions.functions[&name], span));
        }
    }

    fn record_kernel(&self, function: &RecordFunction, span: Span) -> Box<r::Item> {
        self.record_kernel_as(&self.symbol("record_kernel", function.offset), function, span)
    }

    fn record_kernel_as(&self, symbol: &str, function: &RecordFunction, span: Span) -> Box<r::Item> {
        let record = || b::name("record", span);
        let mut parameters = vec![(
            "record".into(),
            b::ty_path(&self.record_symbol(&function.layout), vec![], span),
        )];
        parameters.extend(
            function
                .parameters
                .iter()
                .map(|name| (format!("record_input_{name}"), int_type(span))),
        );
        let mut steps = native::lower_steps(
            &function.instructions,
            span,
            |instruction| -> Result<_, Infallible> {
                Ok(match &instruction.operation {
                    Operation::ReadLocal(name) => b::name(&format!("record_input_{name}"), span),
                    Operation::Integer(number) => b::lit_int(*number, span),
                    Operation::IntegerBinary(operator, left, right) => b::try_expr(
                        native::checked_integer(*operator, *left, *right, span),
                        span,
                    ),
                    Operation::ReadField(index) => field(record(), &record_field(*index), span),
                    Operation::StoreField(index, value) => b::assign(
                        field(record(), &record_field(*index), span),
                        native::value(*value, span),
                        span,
                    ),
                    Operation::ResolveCallee(_) => b::unit(span),
                    Operation::ReadProjection(value, index) => {
                        field(native::value(*value, span), &index.to_string(), span)
                    }
                    Operation::Call(target, args) | Operation::CallProjection(target, args) => {
                        let Operation::ResolveCallee(name) =
                            &function.instructions[target.0].operation
                        else {
                            unreachable!()
                        };
                        let dependency = &self.record_functions.functions[name];
                        let mut arguments = vec![record()];
                        arguments.extend(args.iter().map(|value| native::value(*value, span)));
                        let returned = b::try_expr(
                            b::call(
                                &self.symbol("record_kernel", dependency.offset),
                                arguments,
                                span,
                            ),
                            span,
                        );
                        b::block_expr(
                            vec![
                                b::binding("record_call", None, Some(returned), span),
                                b::stmt(
                                    b::assign(
                                        record(),
                                        field(b::name("record_call", span), "0", span),
                                        span,
                                    ),
                                    span,
                                ),
                            ],
                            Some(field(b::name("record_call", span), "1", span)),
                            span,
                        )
                    }
                })
            },
        )
        .expect("record emission is infallible after proof");
        let value = match &function.output {
            Output::Scalar(value) => native::value(*value, span),
            Output::Projection(_, fields) => tuple(
                fields
                    .iter()
                    .filter_map(|value| match value {
                        ProjectionValue::Integer(ValueId(id)) => {
                            Some(native::value(ValueId(*id), span))
                        }
                        _ => None,
                    })
                    .collect(),
                span,
            ),
        };
        steps.push(tail(
            b::call("Some", vec![tuple(vec![record(), value], span)], span),
            span,
        ));
        b::function(
            symbol,
            parameters,
            option(self.record_return_type(function, span), span),
            b::block(steps, span),
            span,
        )
    }
}

pub(super) fn boundary_event(completed: bool, boxes: u32, span: Span) -> r::Stmt {
    b::stmt(
        b::method(
            b::name("heap", span),
            "source_native_boundary",
            vec![b::lit_bool(completed, span), frames::unsigned(boxes, span)],
            span,
        ),
        span,
    )
}
fn record_field(index: usize) -> String {
    format!("f{index}")
}
fn int_type(span: Span) -> Box<r::Ty> {
    b::ty_path("i64", vec![], span)
}
fn option(ty: Box<r::Ty>, span: Span) -> Box<r::Ty> {
    b::ty_path("Option", vec![ty], span)
}
fn reference(ty: Box<r::Ty>, span: Span) -> Box<r::Ty> {
    Box::new(r::Ty {
        id: r::DUMMY_NODE_ID,
        kind: r::TyKind::Ref(None, ty, r::Mutability::Not),
        span,
    })
}
fn tuple_type(types: Vec<Box<r::Ty>>, span: Span) -> Box<r::Ty> {
    Box::new(r::Ty {
        id: r::DUMMY_NODE_ID,
        kind: r::TyKind::Tup(types.into()),
        span,
    })
}
fn tuple(values: Vec<Box<r::Expr>>, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Tup(values.into()), span)
}
fn array(values: Vec<Box<r::Expr>>, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Array(values.into()), span)
}
fn tail(value: Box<r::Expr>, span: Span) -> r::Stmt {
    r::Stmt {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::StmtKind::Expr(value),
    }
}

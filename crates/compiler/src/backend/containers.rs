use super::{Lowering, Type, b, p, r};
use rustc_span::{Ident, Span, Symbol};
use rustpython_ast::Ranged;
use std::collections::BTreeMap;

enum ComprehensionValue<'a> {
    List(&'a p::Expr),
    Set(&'a p::Expr),
    Dict(&'a p::Expr, &'a p::Expr),
}

impl Lowering<'_> {
    pub(super) fn owned_list_literal(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Box<r::Expr>, String> {
        if let p::Expr::BinOp(binary) = expression {
            if binary.op == p::Operator::Mult {
                let span = self.span(expression);
                let left_name = self.temporary();
                let right_name = self.temporary();
                let (left, right, list_on_left) = if matches!(&*binary.left, p::Expr::List(_)) {
                    (
                        self.owned_list_literal(&binary.left)?,
                        self.expression(&binary.right)?,
                        true,
                    )
                } else {
                    (
                        self.expression(&binary.left)?,
                        self.owned_list_literal(&binary.right)?,
                        false,
                    )
                };
                let statements = vec![
                    b::binding(&left_name, None, Some(left), span),
                    b::binding(&right_name, None, Some(right), span),
                ];
                let (list, count) = if list_on_left {
                    (left_name, right_name)
                } else {
                    (right_name, left_name)
                };
                return Ok(b::block_expr(
                    statements,
                    Some(b::try_expr(
                        b::method(
                            b::name(&list, span),
                            "repeat",
                            vec![b::name(&count, span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
            }
        }
        let p::Expr::List(list) = expression else {
            return Err(self.error(
                expression,
                "owned list initialization requires a list literal",
            ));
        };
        let Type::List(element) = self.kind(expression)? else {
            return Err("invalid owned list type".into());
        };
        let span = self.span(expression);
        let values = list
            .elts
            .iter()
            .map(|item| {
                let value = self.expression(item)?;
                self.coerce(value, &self.kind(item)?, &element, self.span(item))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let array = b::expr(r::ExprKind::Array(values.into()), span);
        Ok(b::call(
            "pyrustc_runtime::OwnedList::from_vec",
            vec![b::call("Vec::from", vec![array], span)],
            span,
        ))
    }
    pub(super) fn container_expression(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(expression);
        let result = match expression {
            p::Expr::List(node) => {
                let Type::List(element) = self.kind(expression)? else {
                    return Err(
                        self.error(expression, "list expression has an invalid checked type")
                    );
                };
                let mut statements = Vec::new();
                let mut values = Vec::new();
                for item in &node.elts {
                    let value = self.expression(item)?;
                    let value = self.coerce(value, &self.kind(item)?, &element, self.span(item))?;
                    let name = self.temporary();
                    statements.extend(self.traced_binding(
                        &name,
                        None,
                        value,
                        &element,
                        self.span(item),
                    )?);
                    values.push(b::name(&name, span));
                }
                let array = b::expr(r::ExprKind::Array(values.into()), span);
                let value = b::call(
                    "pyrustc_runtime::List::from_vec",
                    vec![b::call("Vec::from", vec![array], span)],
                    span,
                );
                b::block_expr(statements, Some(value), span)
            }
            p::Expr::Tuple(node) => {
                if let Type::TupleVar(element) = self.kind(expression)? {
                    let mut statements = Vec::new();
                    let mut values = Vec::new();
                    for item in &node.elts {
                        let value = self.expression(item)?;
                        let value =
                            self.coerce(value, &self.kind(item)?, &element, self.span(item))?;
                        let name = self.temporary();
                        statements.extend(self.traced_binding(
                            &name,
                            None,
                            value,
                            &element,
                            self.span(item),
                        )?);
                        values.push(b::name(&name, span));
                    }
                    let array = b::expr(r::ExprKind::Array(values.into()), span);
                    b::block_expr(
                        statements,
                        Some(b::call(
                            "pyrustc_runtime::PyTuple::from_vec",
                            vec![b::call("Vec::from", vec![array], span)],
                            span,
                        )),
                        span,
                    )
                } else if node.elts.is_empty() {
                    b::name("pyrustc_runtime::EmptyTuple", span)
                } else {
                    let mut statements = Vec::new();
                    let mut values = Vec::new();
                    for item in &node.elts {
                        let value = self.expression(item)?;
                        let name = self.temporary();
                        statements.extend(self.traced_binding(
                            &name,
                            None,
                            value,
                            &self.kind(item)?,
                            self.span(item),
                        )?);
                        values.push(b::name(&name, span));
                    }
                    b::block_expr(
                        statements,
                        Some(b::expr(r::ExprKind::Tup(values.into()), span)),
                        span,
                    )
                }
            }
            p::Expr::Dict(node) => {
                let Type::Dict(key_type, value_type) = self.kind(expression)? else {
                    return Err(self.error(
                        expression,
                        "dictionary expression has an invalid checked type",
                    ));
                };
                if matches!(key_type.as_ref(), Type::Int | Type::Bool | Type::Str)
                    && matches!(value_type.as_ref(), Type::Int | Type::Bool | Type::Str | Type::Float | Type::None)
                    && node.keys.iter().all(Option::is_some)
                {
                    let mut pairs = Vec::with_capacity(node.keys.len());
                    for (key, value) in node.keys.iter().zip(&node.values) {
                        let key = key.as_ref().expect("literal key");
                        let lowered_key = self.expression(key)?;
                        let lowered_key = self.coerce(lowered_key, &self.kind(key)?, &key_type, self.span(key))?;
                        let lowered_value = self.expression(value)?;
                        let lowered_value = self.coerce(lowered_value, &self.kind(value)?, &value_type, self.span(value))?;
                        pairs.push(b::expr(r::ExprKind::Tup(vec![lowered_key, lowered_value].into()), span));
                    }
                    return Ok(Some(b::try_expr(
                        b::call("pyrustc_runtime::Dict::from_scalar_literal", vec![b::expr(r::ExprKind::Array(pairs.into()), span)], span),
                        span,
                    )));
                }
                let name = self.temporary();
                let constructor = b::call("pyrustc_runtime::Dict::new", vec![], span);
                let mut statements = self.traced_binding(
                    &name,
                    Some(self.native_type(&self.kind(expression)?, span)?),
                    constructor,
                    &self.kind(expression)?,
                    span,
                )?;
                for (key, value) in node.keys.iter().zip(&node.values) {
                    if let Some(key) = key {
                        let lowered_key = self.expression(key)?;
                        let lowered_key =
                            self.coerce(lowered_key, &self.kind(key)?, &key_type, self.span(key))?;
                        let key_name = self.temporary();
                        statements.extend(self.traced_binding(
                            &key_name,
                            None,
                            lowered_key,
                            &key_type,
                            self.span(key),
                        )?);
                        let lowered_value = self.expression(value)?;
                        let lowered_value = self.coerce(
                            lowered_value,
                            &self.kind(value)?,
                            &value_type,
                            self.span(value),
                        )?;
                        statements.push(b::stmt(
                            b::try_expr(
                                b::method(
                                    b::name(&name, span),
                                    "set",
                                    vec![b::name(&key_name, span), lowered_value],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ));
                    } else {
                        let source = self.expression(value)?;
                        statements.push(b::stmt(
                            b::try_expr(
                                b::method(
                                    b::name(&name, span),
                                    "update",
                                    vec![b::borrow(source, span)],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ));
                    }
                }
                b::block_expr(statements, Some(b::name(&name, span)), span)
            }
            p::Expr::Set(node) => {
                let Type::Set(element_type) = self.kind(expression)? else {
                    return Err(
                        self.error(expression, "set expression has an invalid checked type")
                    );
                };
                let name = self.temporary();
                let constructor = b::call("pyrustc_runtime::Set::new", vec![], span);
                let mut statements = self.traced_binding(
                    &name,
                    Some(self.native_type(&self.kind(expression)?, span)?),
                    constructor,
                    &self.kind(expression)?,
                    span,
                )?;
                for item in &node.elts {
                    let value = self.expression(item)?;
                    let value =
                        self.coerce(value, &self.kind(item)?, &element_type, self.span(item))?;
                    statements.push(b::stmt(
                        b::try_expr(
                            b::method(b::name(&name, span), "add", vec![value], span),
                            span,
                        ),
                        span,
                    ));
                }
                b::block_expr(statements, Some(b::name(&name, span)), span)
            }
            p::Expr::Subscript(node) => self.container_subscript(node, expression)?,
            p::Expr::Slice(_) => {
                return Err(self.error(
                    expression,
                    "slice values must be used inside an index operation",
                ));
            }
            p::Expr::ListComp(node) => self.comprehension(
                expression,
                &node.generators,
                ComprehensionValue::List(&node.elt),
            )?,
            p::Expr::SetComp(node) => self.comprehension(
                expression,
                &node.generators,
                ComprehensionValue::Set(&node.elt),
            )?,
            p::Expr::DictComp(node) => self.comprehension(
                expression,
                &node.generators,
                ComprehensionValue::Dict(&node.key, &node.value),
            )?,
            _ => return Ok(None),
        };
        Ok(Some(result))
    }

    fn container_subscript(
        &mut self,
        node: &p::ExprSubscript,
        expression: &p::Expr,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(expression);
        let receiver = self.string_receiver(&node.value, &[&node.slice])?;
        let receiver_name = self.temporary();
        let mut prefix = self.traced_binding(
            &receiver_name,
            None,
            receiver,
            &self.kind(&node.value)?,
            span,
        )?;
        let receiver = b::name(&receiver_name, span);
        let receiver_type = self.kind(&node.value)?;
        if let p::Expr::Slice(slice) = &*node.slice {
            if let Type::Tuple(items) = &receiver_type {
                let value = self.tuple_slice(receiver, items, slice, expression)?;
                return Ok(b::block_expr(prefix, Some(value), span));
            }
            let arguments = [&slice.lower, &slice.upper, &slice.step]
                .into_iter()
                .map(|bound| match bound {
                    Some(bound) => {
                        let value = self.expression(bound)?;
                        let name = self.temporary();
                        prefix.push(b::binding(&name, None, Some(value), self.span(&**bound)));
                        Ok(b::call(
                            "Some",
                            vec![b::name(&name, span)],
                            self.span(&**bound),
                        ))
                    }
                    None => Ok(b::name("None", span)),
                })
                .collect::<Result<Vec<_>, String>>()?;
            let sliced = match receiver_type {
                Type::List(_) | Type::TupleVar(_) | Type::Bytes => {
                    b::method(receiver, "slice", arguments, span)
                }
                Type::Str => {
                    let mut arguments = arguments;
                    arguments.insert(0, b::borrow(receiver, span));
                    b::call("pyrustc_runtime::str_slice", arguments, span)
                }
                _ => return Err(self.error(expression, "this value does not support slicing")),
            };
            return Ok(b::block_expr(prefix, Some(b::try_expr(sliced, span)), span));
        }
        let index = self.expression(&node.slice)?;
        let index_name = self.temporary();
        prefix.push(b::binding(
            &index_name,
            None,
            Some(index),
            self.span(&*node.slice),
        ));
        let index = b::name(&index_name, span);
        let nonnegative = self.proven_nonnegative_list_index(node);
        let value = match receiver_type {
            Type::List(_) if nonnegative => Ok(b::try_expr(
                b::method(
                    receiver,
                    "get_nonnegative",
                    vec![b::expr(
                        r::ExprKind::Cast(index, b::ty_path("usize", vec![], span)),
                        span,
                    )],
                    span,
                ),
                span,
            )),
            Type::List(_) | Type::TupleVar(_) | Type::Bytes => Ok(b::try_expr(
                b::method(receiver, "get", vec![index], span),
                span,
            )),
            Type::Dict(_, _) => Ok(b::try_expr(
                b::method(receiver, "get", vec![b::borrow(index, span)], span),
                span,
            )),
            Type::Str => Ok(b::try_expr(
                b::call(
                    "pyrustc_runtime::str_get",
                    vec![b::borrow(receiver, span), index],
                    span,
                ),
                span,
            )),
            Type::Tuple(items) => {
                self.tuple_index(receiver, &items, index, expression, &node.slice)
            }
            _ => Err(self.error(expression, "this value does not support indexing")),
        }?;
        Ok(b::block_expr(prefix, Some(value), span))
    }

    fn tuple_index(
        &mut self,
        receiver: Box<r::Expr>,
        items: &[Type],
        index: Box<r::Expr>,
        expression: &p::Expr,
        original_index: &p::Expr,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(expression);
        let name = self.temporary();
        let mut statements = vec![b::binding(&name, None, Some(receiver), span)];
        if let Some(index) = constant_integer(original_index) {
            let index = if index < 0 {
                items.len() as i128 + index as i128
            } else {
                index as i128
            };
            let index = usize::try_from(index)
                .ok()
                .filter(|index| *index < items.len())
                .ok_or_else(|| self.error(expression, "tuple index is outside its fixed length"))?;
            return Ok(b::block_expr(
                statements,
                Some(tuple_field(&name, index, span)),
                span,
            ));
        }
        if items.is_empty() {
            return Err(self.error(expression, "an empty tuple cannot be indexed"));
        }
        let index_name = self.temporary();
        let normalized = b::try_expr(
            b::call(
                "pyrustc_runtime::normalize_index",
                vec![
                    index,
                    b::expr(
                        r::ExprKind::Cast(
                            b::lit_int(items.len() as i64, span),
                            b::ty_path("usize", vec![], span),
                        ),
                        span,
                    ),
                ],
                span,
            ),
            span,
        );
        statements.push(b::binding(&index_name, None, Some(normalized), span));
        let target = self.kind(expression)?;
        let last = items.len() - 1;
        let mut result =
            self.coerce(tuple_field(&name, last, span), &items[last], &target, span)?;
        for index in (0..last).rev() {
            let condition = b::binary(
                r::BinOpKind::Eq,
                b::expr(
                    r::ExprKind::Cast(b::name(&index_name, span), b::ty_path("i64", vec![], span)),
                    span,
                ),
                b::lit_int(index as i64, span),
                span,
            );
            let value = self.coerce(
                tuple_field(&name, index, span),
                &items[index],
                &target,
                span,
            )?;
            result = b::expr(
                r::ExprKind::If(
                    condition,
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(value),
                            span,
                        }],
                        span,
                    ),
                    Some(b::block_expr(vec![], Some(result), span)),
                ),
                span,
            );
        }
        Ok(b::block_expr(statements, Some(result), span))
    }

    fn tuple_slice(
        &mut self,
        receiver: Box<r::Expr>,
        items: &[Type],
        slice: &p::ExprSlice,
        expression: &p::Expr,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(expression);
        if let Type::TupleVar(element) = self.kind(expression)? {
            let receiver = self.coerce(
                receiver,
                &Type::Tuple(items.to_vec()),
                &Type::TupleVar(element),
                span,
            )?;
            let receiver_name = self.temporary();
            let mut prefix = vec![b::binding(&receiver_name, None, Some(receiver), span)];
            let arguments = [&slice.lower, &slice.upper, &slice.step]
                .into_iter()
                .map(|bound| match bound {
                    Some(bound) => {
                        let value = self.expression(bound)?;
                        let name = self.temporary();
                        prefix.push(b::binding(&name, None, Some(value), self.span(&**bound)));
                        Ok(b::call("Some", vec![b::name(&name, span)], span))
                    }
                    None => Ok(b::name("None", span)),
                })
                .collect::<Result<Vec<_>, String>>()?;
            return Ok(b::block_expr(
                prefix,
                Some(b::try_expr(
                    b::method(b::name(&receiver_name, span), "slice", arguments, span),
                    span,
                )),
                span,
            ));
        }
        let mut bounds = Vec::new();
        for bound in [&slice.lower, &slice.upper, &slice.step] {
            bounds.push(match bound {
                Some(bound) => Some(constant_integer(bound).ok_or_else(|| {
                    self.error(
                        &**bound,
                        "tuple slice bounds must currently be constant integers",
                    )
                })?),
                None => None,
            });
        }
        let indices =
            pyrustc_runtime::slice_positions(items.len(), bounds[0], bounds[1], bounds[2])
                .map_err(|error| self.error(expression, &error.to_string()))?;
        let name = self.temporary();
        let tuple = if indices.is_empty() {
            b::name("pyrustc_runtime::EmptyTuple", span)
        } else {
            b::expr(
                r::ExprKind::Tup(
                    indices
                        .into_iter()
                        .map(|index| tuple_field(&name, index, span))
                        .collect(),
                ),
                span,
            )
        };
        Ok(b::block_expr(
            vec![b::binding(&name, None, Some(receiver), span)],
            Some(tuple),
            span,
        ))
    }

    pub(super) fn iterable(&mut self, node: &p::Expr) -> Result<Box<r::Expr>, String> {
        if let Some(value) = self.owned_map_iterable(node)? {
            return Ok(value);
        }
        let span = self.span(node);
        let value = self.expression(node)?;
        let source_type = self.kind(node)?;
        let source_name = self.temporary();
        let statements = self.traced_binding(&source_name, None, value, &source_type, span)?;
        let value = if self.capture_graph.is_some() && source_type.graph_bearing() {
            b::method(b::name(&source_name, span), "clone", vec![], span)
        } else {
            b::name(&source_name, span)
        };
        let iterator = match source_type.clone() {
            Type::List(_) | Type::Range | Type::TupleVar(_) | Type::Bytes => {
                Ok(b::method(value, "iter", vec![], span))
            }
            Type::Generator(..) => Ok(b::try_expr(
                b::call(
                    "pyrustc_runtime::PyIterable::py_iter",
                    vec![b::borrow(value, span)],
                    span,
                ),
                span,
            )),
            Type::Dict(_, _) | Type::Set(_) | Type::DictView(_, _) => {
                Ok(b::try_expr(b::method(value, "iter", vec![], span), span))
            }
            Type::Str => Ok(b::call(
                "pyrustc_runtime::str_iter",
                vec![b::borrow(value, span)],
                span,
            )),
            Type::Tuple(items) => {
                if items.is_empty() {
                    return Err(self.error(
                        node,
                        "iteration of an empty tuple requires a contextual element type",
                    ));
                }
                let target = Type::union(items.clone());
                let name = self.temporary();
                let mut values = Vec::new();
                for (index, ty) in items.iter().enumerate() {
                    let value = self.coerce(tuple_field(&name, index, span), ty, &target, span)?;
                    values.push(b::call("Ok", vec![value], span));
                }
                let array = b::expr(r::ExprKind::Array(values.into()), span);
                let iterator = b::method(
                    b::call("Vec::from", vec![array], span),
                    "into_iter",
                    vec![],
                    span,
                );
                Ok(b::block_expr(
                    vec![b::binding(&name, None, Some(value), span)],
                    Some(iterator),
                    span,
                ))
            }
            other => Err(self.error(node, &format!("iteration over {other} is not lowered"))),
        }?;
        let iterator = if let Some(graph) = self
            .capture_graph
            .clone()
            .filter(|_| source_type.graph_bearing())
        {
            b::try_expr(
                b::method(
                    b::name(&graph, span),
                    "trace_iterator",
                    vec![
                        iterator,
                        b::method(b::name(&source_name, span), "clone", vec![], span),
                    ],
                    span,
                ),
                span,
            )
        } else {
            iterator
        };
        Ok(b::block_expr(statements, Some(iterator), span))
    }

    fn comprehension(
        &mut self,
        expression: &p::Expr,
        generators: &[p::Comprehension],
        value: ComprehensionValue<'_>,
    ) -> Result<Box<r::Expr>, String> {
        let Some(first) = generators.first() else {
            return Err(self.error(expression, "comprehension requires an iterable"));
        };
        let span = self.span(expression);
        let first_iterator = self.iterable(&first.iter)?;
        let iterator_name = self.temporary();
        let result_name = self.temporary();
        let result_type = self.kind(expression)?;
        let constructor = match &value {
            ComprehensionValue::List(_) => "pyrustc_runtime::List::new",
            ComprehensionValue::Set(_) => "pyrustc_runtime::Set::new",
            ComprehensionValue::Dict(_, _) => "pyrustc_runtime::Dict::new",
        };
        let previous_variables = self.variables.clone();
        let previous_entry = self.entry_scope;
        let previous_cells = self.cells.clone();
        let previous_protected = self.protected_locals.clone();
        let mut targets = BTreeMap::new();
        for generator in generators {
            if generator.is_async {
                return Err(self.error(&generator.iter, "async comprehension lowering is pending"));
            }
            self.comprehension_targets(&generator.target, &mut targets)?;
        }
        self.variables.extend(targets.clone());
        let wrapper = p::Stmt::Expr(p::StmtExpr {
            range: expression.range(),
            value: Box::new(expression.clone()),
        });
        let captured = self.captured_locals(&[wrapper]);
        for name in targets.keys() {
            self.cells.remove(name);
            self.protected_locals.remove(name);
            if captured.contains(name)
                || self.capture_graph.is_some() && targets[name].graph_bearing()
            {
                self.cells.insert(name.clone());
            }
        }
        self.entry_scope = false;
        let lowered = (|| {
            let mut statements = vec![b::binding(&iterator_name, None, Some(first_iterator), span)];
            let accumulator = b::call(constructor, vec![], span);
            statements.extend(self.traced_binding(
                &result_name,
                Some(self.native_type(&result_type, span)?),
                accumulator,
                &result_type,
                span,
            )?);
            for (name, ty) in targets {
                let native = self.native_type(&ty, span)?;
                let (native, initial) = if self.cells.contains(&name) {
                    (
                        b::ty_path("pyrustc_runtime::Cell", vec![native], span),
                        Some(b::call("pyrustc_runtime::Cell::graph_new", vec![], span)),
                    )
                } else {
                    (native, None)
                };
                let name = format!("py_v_{name}");
                if let Some(initial) = initial {
                    statements.extend(self.traced_binding(
                        &name,
                        Some(native),
                        initial,
                        &ty,
                        span,
                    )?);
                } else {
                    statements.push(b::binding(&name, Some(native), None, span));
                }
            }
            let body = self.comprehension_insert(&result_name, &result_type, value, span)?;
            let repeated = self.comprehension_loop(generators, 0, &iterator_name, body, span)?;
            statements.push(b::stmt(repeated, span));
            Ok(b::block_expr(
                statements,
                Some(b::name(&result_name, span)),
                span,
            ))
        })();
        self.variables = previous_variables;
        self.entry_scope = previous_entry;
        self.cells = previous_cells;
        self.protected_locals = previous_protected;
        lowered
    }

    fn comprehension_targets(
        &self,
        target: &p::Expr,
        names: &mut BTreeMap<String, Type>,
    ) -> Result<(), String> {
        match target {
            p::Expr::Name(name) => {
                names.insert(name.id.to_string(), self.kind(target)?);
                Ok(())
            }
            p::Expr::Tuple(tuple) => {
                for item in &tuple.elts {
                    self.comprehension_targets(item, names)?;
                }
                Ok(())
            }
            _ => Err(self.error(
                target,
                "comprehension targets must be declared names or fixed tuples",
            )),
        }
    }

    fn comprehension_insert(
        &mut self,
        name: &str,
        result_type: &Type,
        value: ComprehensionValue<'_>,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let mut statements = Vec::new();
        let insertion = match (result_type, value) {
            (Type::List(target), ComprehensionValue::List(source))
            | (Type::Set(target), ComprehensionValue::Set(source)) => {
                let value = self.expression(source)?;
                let value = self.coerce(value, &self.kind(source)?, target, self.span(source))?;
                let method = if matches!(result_type, Type::List(_)) {
                    "append"
                } else {
                    "add"
                };
                b::method(b::name(name, span), method, vec![value], span)
            }
            (Type::Dict(key_type, value_type), ComprehensionValue::Dict(key, value)) => {
                let key_value = self.expression(key)?;
                let key_value =
                    self.coerce(key_value, &self.kind(key)?, key_type, self.span(key))?;
                let key_name = self.temporary();
                statements.extend(self.traced_binding(
                    &key_name,
                    None,
                    key_value,
                    key_type,
                    self.span(key),
                )?);
                let item_value = self.expression(value)?;
                let item_value =
                    self.coerce(item_value, &self.kind(value)?, value_type, self.span(value))?;
                b::method(
                    b::name(name, span),
                    "set",
                    vec![b::name(&key_name, span), item_value],
                    span,
                )
            }
            _ => return Err("comprehension has an inconsistent checked result type".to_owned()),
        };
        statements.push(b::stmt(b::try_expr(insertion, span), span));
        Ok(statements)
    }

    fn comprehension_loop(
        &mut self,
        generators: &[p::Comprehension],
        index: usize,
        first_iterator: &str,
        insertion: Vec<r::Stmt>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let generator = &generators[index];
        let iterator = if index == 0 {
            b::name(first_iterator, span)
        } else {
            self.iterable(&generator.iter)?
        };
        let element_type = self
            .kind(&generator.iter)?
            .iterable_element()
            .ok_or_else(|| {
                self.error(
                    &generator.iter,
                    "comprehension source has no iterable element type",
                )
            })?;
        let yielded_name = self.temporary();
        let yielded = b::try_expr(b::name(&yielded_name, span), span);
        let mut body =
            self.comprehension_assign(&generator.target, yielded, &element_type, span)?;
        let mut continuation = if index + 1 == generators.len() {
            insertion
        } else {
            vec![b::stmt(
                self.comprehension_loop(generators, index + 1, first_iterator, insertion, span)?,
                span,
            )]
        };
        for condition in generator.ifs.iter().rev() {
            let condition = self.truth(condition)?;
            continuation = vec![b::stmt(
                b::expr(
                    r::ExprKind::If(condition, b::block(continuation, span), None),
                    span,
                ),
                span,
            )];
        }
        body.extend(continuation);
        Ok(b::expr(
            r::ExprKind::ForLoop(Box::new(r::ForLoop {
                pat: b::pattern(&yielded_name, false, span),
                iter: iterator,
                body: b::block(body, span),
                label: None,
                kind: r::ForLoopKind::For,
            })),
            span,
        ))
    }

    fn comprehension_assign(
        &mut self,
        target: &p::Expr,
        value: Box<r::Expr>,
        source: &Type,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        if let p::Expr::Tuple(tuple) = target {
            let Type::Tuple(items) = source else {
                return Err(self.error(target, "tuple target requires a fixed tuple value"));
            };
            if tuple.elts.len() != items.len() {
                return Err(self.error(target, "tuple target has a different number of elements"));
            }
            let name = self.temporary();
            let mut statements = vec![b::binding(&name, None, Some(value), span)];
            for (index, (target, ty)) in tuple.elts.iter().zip(items).enumerate() {
                statements.extend(self.comprehension_assign(
                    target,
                    tuple_field(&name, index, span),
                    ty,
                    span,
                )?);
            }
            return Ok(statements);
        }
        let value = self.coerce(value, source, &self.target_type(target)?, span)?;
        Ok(vec![b::stmt(self.store(target, value)?, span)])
    }
}

fn tuple_field(name: &str, index: usize, span: Span) -> Box<r::Expr> {
    let field = Ident::new(Symbol::intern(&index.to_string()), span);
    let value = b::expr(r::ExprKind::Field(b::name(name, span), field), span);
    b::method(value, "clone", vec![], span)
}

fn constant_integer(expression: &p::Expr) -> Option<i64> {
    match expression {
        p::Expr::Constant(node) => match &node.value {
            p::Constant::Int(value) => value.to_string().parse().ok(),
            _ => None,
        },
        p::Expr::UnaryOp(node) if node.op == p::UnaryOp::USub => match &*node.operand {
            p::Expr::Constant(constant) => match &constant.value {
                p::Constant::Int(value) => format!("-{value}").parse().ok(),
                _ => None,
            },
            _ => None,
        },
        p::Expr::UnaryOp(node) if node.op == p::UnaryOp::UAdd => constant_integer(&node.operand),
        _ => None,
    }
}

use super::{Lowering, Span, Type, b, p, r};

impl Lowering<'_> {
    pub(super) fn arithmetic(
        &mut self,
        operator: &p::Operator,
        left: &p::Expr,
        right: &p::Expr,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let left_type = self.kind(left)?;
        let right_type = self.kind(right)?;
        let left_value = self.expression(left)?;
        let right_value = self.expression(right)?;
        let left_temporary = self.temporary();
        let right_temporary = self.temporary();
        let mut values =
            self.traced_binding(&left_temporary, None, left_value, &left_type, span)?;
        values.extend(self.traced_binding(
            &right_temporary,
            None,
            right_value,
            &right_type,
            span,
        )?);
        let result = self.binary_values(
            operator,
            b::name(&left_temporary, span),
            &left_type,
            b::name(&right_temporary, span),
            &right_type,
            integer_constant(right),
            span,
        )?;
        Ok(b::block_expr(values, Some(result), span))
    }

    pub(super) fn augmented_assignment(
        &mut self,
        assignment: &p::StmtAugAssign,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(assignment);
        let left_type = self.kind(&assignment.target)?;
        let right_type = self.kind(&assignment.value)?;
        let mut statements = Vec::new();
        let mut subscript_location = None;
        let mut attribute_location = None;

        let previous_value = match &*assignment.target {
            p::Expr::Name(_) => self.expression(&assignment.target)?,
            p::Expr::Subscript(subscript) => {
                let receiver_type = self.kind(&subscript.value)?;
                let receiver = self.expression(&subscript.value)?;
                let receiver_name = self.temporary();
                statements.extend(self.traced_binding(
                    &receiver_name,
                    None,
                    receiver,
                    &receiver_type,
                    span,
                )?);

                let index = self.expression(&subscript.slice)?;
                let index_name = self.temporary();
                statements.extend(self.traced_binding(
                    &index_name,
                    None,
                    index,
                    &self.kind(&subscript.slice)?,
                    span,
                )?);
                let index = b::name(&index_name, span);
                let index = match receiver_type {
                    Type::List(_) => index,
                    Type::Dict(_, _) => b::borrow(index, span),
                    _ => {
                        return Err(self.error(
                            &*assignment.target,
                            "augmented item assignment requires a list or dictionary",
                        ));
                    }
                };
                let previous = b::try_expr(
                    b::method(b::name(&receiver_name, span), "get", vec![index], span),
                    span,
                );
                subscript_location = Some((receiver_name, index_name));
                previous
            }
            p::Expr::Attribute(attribute) => {
                let receiver_type = self.kind(&attribute.value)?;
                let receiver = self.expression(&attribute.value)?;
                let receiver_name = self.temporary();
                statements.extend(self.traced_binding(
                    &receiver_name,
                    None,
                    receiver,
                    &receiver_type,
                    span,
                )?);
                let previous = if receiver_type.is_exception() {
                    self.exception_augmented_get(
                        b::method(b::name(&receiver_name, span), "clone", vec![], span),
                        &receiver_type,
                        attribute.attr.as_str(),
                        &left_type,
                        span,
                    )?
                } else {
                    self.class_attribute_value(
                        b::method(b::name(&receiver_name, span), "clone", vec![], span),
                        &receiver_type,
                        attribute.attr.as_str(),
                        span,
                    )?
                };
                attribute_location =
                    Some((receiver_name, receiver_type, attribute.attr.to_string()));
                previous
            }
            _ => {
                return Err(self.error(
                    &*assignment.target,
                    "augmented assignment target does not have a native lowering yet",
                ));
            }
        };

        let previous_name = self.temporary();
        statements.extend(self.traced_binding(
            &previous_name,
            None,
            previous_value,
            &left_type,
            span,
        )?);
        let right_value = self.expression(&assignment.value)?;
        let right_name = self.temporary();
        statements.extend(self.traced_binding(
            &right_name,
            None,
            right_value,
            &right_type,
            span,
        )?);

        let previous = b::name(&previous_name, span);
        let right = b::name(&right_name, span);
        let result = if matches!(left_type, Type::List(_)) && assignment.op == p::Operator::Add {
            let extend = b::try_expr(
                b::method(previous, "extend", vec![b::borrow(right, span)], span),
                span,
            );
            b::block_expr(
                vec![b::stmt(extend, span)],
                Some(b::name(&previous_name, span)),
                span,
            )
        } else if matches!(left_type, Type::List(_)) && assignment.op == p::Operator::Mult {
            let repeat = b::try_expr(
                b::method(previous, "repeat_in_place", vec![right], span),
                span,
            );
            b::block_expr(
                vec![b::stmt(repeat, span)],
                Some(b::name(&previous_name, span)),
                span,
            )
        } else {
            self.binary_values(
                &assignment.op,
                previous,
                &left_type,
                right,
                &right_type,
                integer_constant(&assignment.value),
                span,
            )?
        };
        let result_type = operation_type(
            &assignment.op,
            &left_type,
            &right_type,
            integer_constant(&assignment.value),
        );
        let result = self.coerce(
            result,
            &result_type,
            &self.target_type(&assignment.target)?,
            span,
        )?;
        let store = if let Some((receiver_name, index_name)) = subscript_location {
            b::try_expr(
                b::method(
                    b::name(&receiver_name, span),
                    "set",
                    vec![b::name(&index_name, span), result],
                    span,
                ),
                span,
            )
        } else if let Some((receiver_name, receiver_type, field)) = attribute_location {
            if receiver_type.is_exception() {
                self.exception_augmented_set(
                    b::name(&receiver_name, span),
                    &receiver_type,
                    &field,
                    result,
                    &self.target_type(&assignment.target)?,
                    span,
                )?
            } else {
                self.class_attribute_store(
                    b::name(&receiver_name, span),
                    &receiver_type,
                    &field,
                    result,
                    span,
                )?
            }
        } else {
            self.store(&assignment.target, result)?
        };
        statements.push(b::stmt(store, span));
        Ok(vec![b::stmt(b::block_expr(statements, None, span), span)])
    }

    fn binary_values(
        &mut self,
        operator: &p::Operator,
        left: Box<r::Expr>,
        left_type: &Type,
        right: Box<r::Expr>,
        right_type: &Type,
        exponent: Option<i64>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if *operator == p::Operator::Add {
            if let Some(target) = left_type.tuple_concat_type(right_type) {
                let left_name = self.temporary();
                let right_name = self.temporary();
                let statements = vec![
                    b::binding(&left_name, None, Some(left), span),
                    b::binding(&right_name, None, Some(right), span),
                ];
                let value = if let (Type::Tuple(_), Type::Tuple(left), Type::Tuple(right)) =
                    (&target, left_type, right_type)
                {
                    let mut values = Vec::new();
                    for (name, items) in [(&left_name, left), (&right_name, right)] {
                        for (index, _) in items.iter().enumerate() {
                            let field = rustc_span::Ident::new(
                                rustc_span::Symbol::intern(&index.to_string()),
                                span,
                            );
                            values.push(b::method(
                                b::expr(r::ExprKind::Field(b::name(name, span), field), span),
                                "clone",
                                vec![],
                                span,
                            ));
                        }
                    }
                    if values.is_empty() {
                        b::name("pyrustc_runtime::EmptyTuple", span)
                    } else {
                        b::expr(r::ExprKind::Tup(values.into()), span)
                    }
                } else {
                    let left = self.coerce(b::name(&left_name, span), left_type, &target, span)?;
                    let right =
                        self.coerce(b::name(&right_name, span), right_type, &target, span)?;
                    b::method(left, "concat", vec![b::borrow(right, span)], span)
                };
                return Ok(b::block_expr(statements, Some(value), span));
            }
        }
        if *operator == p::Operator::Mult {
            let target = if *right_type == Type::Int {
                left_type.tuple_repeat_type().map(|target| (target, true))
            } else if *left_type == Type::Int {
                right_type.tuple_repeat_type().map(|target| (target, false))
            } else {
                None
            };
            if let Some((target, left_tuple)) = target {
                let left_name = self.temporary();
                let right_name = self.temporary();
                let statements = vec![
                    b::binding(&left_name, None, Some(left), span),
                    b::binding(&right_name, None, Some(right), span),
                ];
                let (value, source, count) = if left_tuple {
                    (
                        b::name(&left_name, span),
                        left_type,
                        b::name(&right_name, span),
                    )
                } else {
                    (
                        b::name(&right_name, span),
                        right_type,
                        b::name(&left_name, span),
                    )
                };
                let tuple = self.coerce(value, source, &target, span)?;
                return Ok(b::block_expr(
                    statements,
                    Some(b::try_expr(
                        b::method(tuple, "repeat", vec![count], span),
                        span,
                    )),
                    span,
                ));
            }
        }
        match (operator, left_type, right_type) {
            (p::Operator::Add, Type::Str, Type::Str) => {
                return Ok(runtime_call(
                    "str_concat",
                    vec![b::borrow(left, span), b::borrow(right, span)],
                    span,
                ));
            }
            (p::Operator::Mult, Type::Str, Type::Int) => {
                return Ok(runtime_call(
                    "str_repeat",
                    vec![b::borrow(left, span), right],
                    span,
                ));
            }
            (p::Operator::Mult, Type::Int, Type::Str) => {
                return Ok(runtime_call(
                    "str_repeat",
                    vec![b::borrow(right, span), left],
                    span,
                ));
            }
            (p::Operator::Add, Type::List(_), Type::List(_)) => {
                return Ok(b::try_expr(
                    b::method(left, "concat", vec![b::borrow(right, span)], span),
                    span,
                ));
            }
            (p::Operator::Mult, Type::List(_), Type::Int) => {
                return Ok(b::try_expr(
                    b::method(left, "repeat", vec![right], span),
                    span,
                ));
            }
            (p::Operator::Mult, Type::Int, Type::List(_)) => {
                return Ok(b::try_expr(
                    b::method(right, "repeat", vec![left], span),
                    span,
                ));
            }
            _ => {}
        }

        if !left_type.is_numeric() || !right_type.is_numeric() {
            return Err(format!(
                "native arithmetic for {left_type} and {right_type} is not implemented"
            ));
        }
        let float = *left_type == Type::Float || *right_type == Type::Float;
        let bool_bitwise = *left_type == Type::Bool
            && *right_type == Type::Bool
            && matches!(
                operator,
                p::Operator::BitAnd | p::Operator::BitOr | p::Operator::BitXor
            );
        let left = numeric_operand(left, left_type, float, bool_bitwise, span);
        let right = numeric_operand(right, right_type, float, bool_bitwise, span);

        if *operator == p::Operator::Pow && !float {
            return match exponent {
                Some(value) if value < 0 => {
                    let result = runtime_call("int_pow_union", vec![left, right], span);
                    Ok(b::try_expr(b::method(result, "as_b", vec![], span), span))
                }
                Some(_) => Ok(runtime_call("int_pow", vec![left, right], span)),
                None => Ok(runtime_call("int_pow_union", vec![left, right], span)),
            };
        }

        let checked = match operator {
            p::Operator::Add if !float => Some("int_add"),
            p::Operator::Sub if !float => Some("int_sub"),
            p::Operator::Mult if !float => Some("int_mul"),
            p::Operator::FloorDiv => Some(if float {
                "float_floordiv"
            } else {
                "int_floordiv"
            }),
            p::Operator::Mod => Some(if float { "float_mod" } else { "int_mod" }),
            p::Operator::Div => Some(if float { "float_div" } else { "int_truediv" }),
            p::Operator::LShift => Some("int_lshift"),
            p::Operator::RShift => Some("int_rshift"),
            p::Operator::Pow => Some("pow_float"),
            _ => None,
        };
        if let Some(function) = checked {
            return Ok(runtime_call(function, vec![left, right], span));
        }
        let operator = match operator {
            p::Operator::Add => r::BinOpKind::Add,
            p::Operator::Sub => r::BinOpKind::Sub,
            p::Operator::Mult => r::BinOpKind::Mul,
            p::Operator::BitAnd => r::BinOpKind::BitAnd,
            p::Operator::BitOr => r::BinOpKind::BitOr,
            p::Operator::BitXor => r::BinOpKind::BitXor,
            _ => return Err("operator does not have a native arithmetic lowering".to_owned()),
        };
        let value = b::binary(operator, left, right, span);
        Ok(if float {
            self.float_result(value, span)
        } else {
            value
        })
    }
}

fn runtime_call(function: &str, arguments: Vec<Box<r::Expr>>, span: Span) -> Box<r::Expr> {
    b::try_expr(
        b::call(&format!("pyrustc_runtime::{function}"), arguments, span),
        span,
    )
}

fn numeric_operand(
    value: Box<r::Expr>,
    ty: &Type,
    float: bool,
    bool_bitwise: bool,
    span: Span,
) -> Box<r::Expr> {
    let value = if *ty == Type::Bool && !bool_bitwise {
        b::expr(
            r::ExprKind::Cast(value, b::ty_path("i64", vec![], span)),
            span,
        )
    } else {
        value
    };
    if float && *ty != Type::Float {
        b::expr(
            r::ExprKind::Cast(value, b::ty_path("f64", vec![], span)),
            span,
        )
    } else {
        value
    }
}

fn integer_constant(expression: &p::Expr) -> Option<i64> {
    match expression {
        p::Expr::Constant(constant) => match &constant.value {
            p::Constant::Int(value) => value.to_string().parse().ok(),
            _ => None,
        },
        p::Expr::UnaryOp(unary) if unary.op == p::UnaryOp::USub => {
            if let p::Expr::Constant(constant) = &*unary.operand {
                if let p::Constant::Int(value) = &constant.value {
                    return format!("-{value}").parse().ok();
                }
            }
            integer_constant(&unary.operand)?.checked_neg()
        }
        _ => None,
    }
}

fn operation_type(
    operator: &p::Operator,
    left: &Type,
    right: &Type,
    exponent: Option<i64>,
) -> Type {
    if *operator == p::Operator::Add {
        if let Some(result) = left.tuple_concat_type(right) {
            return result;
        }
    }
    if *operator == p::Operator::Mult {
        if *right == Type::Int {
            if let Some(result) = left.tuple_repeat_type() {
                return result;
            }
        }
        if *left == Type::Int {
            if let Some(result) = right.tuple_repeat_type() {
                return result;
            }
        }
    }
    if !left.is_numeric() {
        return left.clone();
    }
    if !right.is_numeric() {
        return right.clone();
    }
    if *left == Type::Float || *right == Type::Float || *operator == p::Operator::Div {
        return Type::Float;
    }
    if *operator == p::Operator::Pow {
        return match exponent {
            Some(value) if value < 0 => Type::Float,
            Some(_) => Type::Int,
            None => Type::union([Type::Int, Type::Float]),
        };
    }
    if *left == Type::Bool
        && *right == Type::Bool
        && matches!(
            operator,
            p::Operator::BitAnd | p::Operator::BitOr | p::Operator::BitXor
        )
    {
        Type::Bool
    } else {
        Type::Int
    }
}

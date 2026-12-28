//! Checked Ruff 0.0.24 to rustpython-ast 0.4 conversion for native compilation.
//! Extended Template nodes require the paired native metadata and lowering.
use ruff_python_ast as r;
use ruff_text_size::{Ranged, TextRange};
use rustpython_ast as p;
use rustpython_ast::Ranged as _;
#[path = "adapter-stmts.rs"]
mod statements;
pub use statements::{module, normalize_definition_ranges, suite};

#[derive(Clone, Debug)]
pub struct Error {
    pub range: TextRange,
    pub message: String,
}
impl Error {
    pub fn new(range: TextRange, message: impl Into<String>) -> Self {
        Self {
            range,
            message: message.into(),
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;

/// Normal parse entry. The production legacy parser uses type_comments=false;
/// requesting the additional typing-comment AST metadata is an explicit gate.
fn validate_parsed(
    parsed: &ruff_python_parser::Parsed<r::Mod>,
    source: &str,
    type_comments: bool,
) -> Result<()> {
    use r::StringFlags;
    use r::token::TokenKind;
    if let Some(error) = parsed.errors().first() {
        return Err(Error::new(error.location, error.to_string()));
    }
    if let Some(error) = parsed.unsupported_syntax_errors().first() {
        return Err(Error::new(error.range, error.to_string()));
    }
    for token in parsed.tokens().iter() {
        let location = token.range();
        let text = source
            .get(location.start().to_usize()..location.end().to_usize())
            .ok_or_else(|| Error::new(location, "token range is outside original source"))?;
        if type_comments
            && token.kind() == TokenKind::Comment
            && text
                .trim_start_matches('#')
                .trim_start()
                .starts_with("type:")
        {
            return Err(Error::new(
                location,
                "type_comments=true requires explicit typing-comment metadata conversion",
            ));
        }
        if matches!(
            token.kind(),
            TokenKind::String | TokenKind::FStringMiddle | TokenKind::TStringMiddle
        ) {
            let flags = token
                .string_flags()
                .ok_or_else(|| Error::new(location, "string token flags are absent"))?;
            if flags.prefix().is_raw()
                || matches!(flags.prefix(), r::str_prefix::AnyStringPrefix::Bytes(_))
            {
                continue;
            }
            let bytes = text.as_bytes();
            let mut index = 0;
            while index < bytes.len() {
                if bytes[index] != b'\\' {
                    index += 1;
                    continue;
                }
                let width = match bytes.get(index + 1) {
                    Some(b'u') => 4,
                    Some(b'U') => 8,
                    _ => {
                        index += 2;
                        continue;
                    }
                };
                if let Some(digits) = text.get(index + 2..index + 2 + width) {
                    if let Ok(value) = u32::from_str_radix(digits, 16) {
                        if (0xd800..=0xdfff).contains(&value) {
                            let start = location.start().to_u32() + index as u32;
                            return Err(Error::new(
                                TextRange::new(start.into(), (start + 2 + width as u32).into()),
                                "lone-surrogate Unicode escapes require a non-scalar native string representation; replacing them with U+FFFD is not allowed",
                            ));
                        }
                    }
                }
                index += 2 + width;
            }
        }
    }
    Ok(())
}
pub fn from_parsed(
    parsed: &ruff_python_parser::Parsed<r::Mod>,
    source: &str,
    type_comments: bool,
) -> Result<p::Mod> {
    validate_parsed(parsed, source, type_comments)?;
    let mut legacy = module(parsed.syntax())?;
    normalize_definition_ranges(&mut legacy, parsed.tokens())?;
    Ok(legacy)
}
pub fn range(value: TextRange) -> p::text_size::TextRange {
    p::text_size::TextRange::new(value.start().to_u32().into(), value.end().to_u32().into())
}
fn ident(value: &r::Identifier) -> p::Identifier {
    value.as_str().into()
}
pub fn expr(value: &r::Expr) -> Result<p::Expr> {
    expr_in::<false>(value)
}
pub fn pattern(value: &r::Pattern) -> Result<p::Pattern> {
    pattern_in::<false>(value)
}
fn boxed<const EXTENDED: bool>(value: &r::Expr) -> Result<Box<p::Expr>> {
    expr_in::<EXTENDED>(value).map(Box::new)
}
fn optional<const EXTENDED: bool>(value: Option<&r::Expr>) -> Result<Option<Box<p::Expr>>> {
    value.map(boxed::<EXTENDED>).transpose()
}
fn expressions<const EXTENDED: bool>(values: &[r::Expr]) -> Result<Vec<p::Expr>> {
    values.iter().map(expr_in::<EXTENDED>).collect()
}
fn context(value: r::ExprContext, location: TextRange) -> Result<p::ExprContext> {
    Ok(match value {
        r::ExprContext::Load => p::ExprContext::Load,
        r::ExprContext::Store => p::ExprContext::Store,
        r::ExprContext::Del => p::ExprContext::Del,
        r::ExprContext::Invalid => {
            return Err(Error::new(
                location,
                "invalid recovered expression context cannot be lowered",
            ));
        }
    })
}
pub fn operator(value: r::Operator) -> p::Operator {
    match value {
        r::Operator::Add => p::Operator::Add,
        r::Operator::Sub => p::Operator::Sub,
        r::Operator::Mult => p::Operator::Mult,
        r::Operator::MatMult => p::Operator::MatMult,
        r::Operator::Div => p::Operator::Div,
        r::Operator::Mod => p::Operator::Mod,
        r::Operator::Pow => p::Operator::Pow,
        r::Operator::LShift => p::Operator::LShift,
        r::Operator::RShift => p::Operator::RShift,
        r::Operator::BitOr => p::Operator::BitOr,
        r::Operator::BitXor => p::Operator::BitXor,
        r::Operator::BitAnd => p::Operator::BitAnd,
        r::Operator::FloorDiv => p::Operator::FloorDiv,
    }
}
fn comparison(value: r::CmpOp) -> p::CmpOp {
    match value {
        r::CmpOp::Eq => p::CmpOp::Eq,
        r::CmpOp::NotEq => p::CmpOp::NotEq,
        r::CmpOp::Lt => p::CmpOp::Lt,
        r::CmpOp::LtE => p::CmpOp::LtE,
        r::CmpOp::Gt => p::CmpOp::Gt,
        r::CmpOp::GtE => p::CmpOp::GtE,
        r::CmpOp::Is => p::CmpOp::Is,
        r::CmpOp::IsNot => p::CmpOp::IsNot,
        r::CmpOp::In => p::CmpOp::In,
        r::CmpOp::NotIn => p::CmpOp::NotIn,
    }
}
fn conversion(value: r::ConversionFlag) -> p::ConversionFlag {
    match value {
        r::ConversionFlag::None => p::ConversionFlag::None,
        r::ConversionFlag::Str => p::ConversionFlag::Str,
        r::ConversionFlag::Ascii => p::ConversionFlag::Ascii,
        r::ConversionFlag::Repr => p::ConversionFlag::Repr,
    }
}
fn constant(value: p::Constant, location: TextRange, kind: Option<String>) -> p::Expr {
    p::ExprConstant {
        range: range(location),
        value,
        kind,
    }
    .into()
}
fn integer(value: &r::Int, location: TextRange) -> Result<p::bigint::BigInt> {
    if let Some(value) = value.as_u64() {
        return Ok(value.into());
    }
    let literal = value.to_string().replace('_', "");
    let (digits, base) = match literal.get(..2) {
        Some("0x" | "0X") => (&literal[2..], 16),
        Some("0o" | "0O") => (&literal[2..], 8),
        Some("0b" | "0B") => (&literal[2..], 2),
        _ => (&*literal, 10),
    };
    p::bigint::BigInt::parse_bytes(digits.as_bytes(), base).ok_or_else(|| {
        Error::new(
            location,
            "integer literal cannot be represented without loss",
        )
    })
}
fn comprehension<const EXTENDED: bool>(value: &r::Comprehension) -> Result<p::Comprehension> {
    Ok(p::Comprehension {
        range: range(value.range).into(),
        target: expr_in::<EXTENDED>(&value.target)?,
        iter: expr_in::<EXTENDED>(&value.iter)?,
        ifs: expressions::<EXTENDED>(&value.ifs)?,
        is_async: value.is_async,
    })
}
fn comprehensions<const EXTENDED: bool>(
    values: &[r::Comprehension],
) -> Result<Vec<p::Comprehension>> {
    values.iter().map(comprehension::<EXTENDED>).collect()
}
fn keyword<const EXTENDED: bool>(value: &r::Keyword) -> Result<p::Keyword> {
    Ok(p::Keyword {
        range: range(value.range),
        arg: value.arg.as_ref().map(ident),
        value: expr_in::<EXTENDED>(&value.value)?,
    })
}

fn push_literal(values: &mut Vec<p::Expr>, text: &str, location: TextRange) {
    if text.is_empty() {
        return;
    }
    if let Some(p::Expr::Constant(previous)) = values.last_mut() {
        if let p::Constant::Str(existing) = &mut previous.value {
            existing.push_str(text);
            previous.range =
                p::text_size::TextRange::new(previous.range.start(), range(location).end());
            return;
        }
    }
    values.push(constant(p::Constant::Str(text.into()), location, None));
}
/// CPython 3.14 exposes expression text with comments outside quoted strings
/// removed (Parser/lexer/lexer.c:set_ftstring_expr). Keep raw source separately.
fn python_expression_text(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut output = String::new();
    let mut chars = normalized.chars().peekable();
    let mut quote = None;
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            match quote {
                None => quote = Some(ch),
                Some(current) if current == ch => quote = None,
                _ => {}
            }
            output.push(ch);
            continue;
        }
        if ch == '#' && quote.is_none() {
            while chars.peek().is_some_and(|ch| *ch != '\n') {
                chars.next();
            }
            continue;
        }
        output.push(ch);
    }
    output
}
fn formatted_elements<const EXTENDED: bool>(
    elements: &r::InterpolatedStringElements,
) -> Result<Vec<p::Expr>> {
    let mut values = Vec::new();
    for element in elements.iter() {
        match element {
            r::InterpolatedStringElement::Literal(value) => {
                push_literal(&mut values, &value.value, value.range)
            }
            r::InterpolatedStringElement::Interpolation(value) => {
                if let Some(debug) = &value.debug_text {
                    push_literal(
                        &mut values,
                        &python_expression_text(debug.as_str()),
                        value.range,
                    );
                }
                let flag = if value.debug_text.is_some()
                    && value.format_spec.is_none()
                    && value.conversion == r::ConversionFlag::None
                {
                    p::ConversionFlag::Repr
                } else {
                    conversion(value.conversion)
                };
                let format_spec = value
                    .format_spec
                    .as_ref()
                    .map(|spec| {
                        Ok::<_, Error>(Box::new(
                            p::ExprJoinedStr {
                                range: range(spec.range),
                                values: formatted_elements::<EXTENDED>(&spec.elements)?,
                            }
                            .into(),
                        ))
                    })
                    .transpose()?;
                values.push(
                    p::ExprFormattedValue {
                        range: range(value.range),
                        value: boxed::<EXTENDED>(&value.expression)?,
                        conversion: flag,
                        format_spec,
                    }
                    .into(),
                );
            }
        }
    }
    Ok(values)
}

/// All ordinary expression variants are explicit, including future/unsupported
/// boundaries; a recovered node is never replaced with None or an empty AST.
pub fn expr_in<const EXTENDED: bool>(value: &r::Expr) -> Result<p::Expr> {
    let at = value.range();
    let loc = range(at);
    Ok(match value {
        r::Expr::BoolOp(v) => p::ExprBoolOp {
            range: loc,
            op: match v.op {
                r::BoolOp::And => p::BoolOp::And,
                r::BoolOp::Or => p::BoolOp::Or,
            },
            values: expressions::<EXTENDED>(&v.values)?,
        }
        .into(),
        r::Expr::Named(v) => p::ExprNamedExpr {
            range: loc,
            target: boxed::<EXTENDED>(&v.target)?,
            value: boxed::<EXTENDED>(&v.value)?,
        }
        .into(),
        r::Expr::BinOp(v) => p::ExprBinOp {
            range: loc,
            left: boxed::<EXTENDED>(&v.left)?,
            op: operator(v.op),
            right: boxed::<EXTENDED>(&v.right)?,
        }
        .into(),
        r::Expr::UnaryOp(v) => p::ExprUnaryOp {
            range: loc,
            op: match v.op {
                r::UnaryOp::Invert => p::UnaryOp::Invert,
                r::UnaryOp::Not => p::UnaryOp::Not,
                r::UnaryOp::UAdd => p::UnaryOp::UAdd,
                r::UnaryOp::USub => p::UnaryOp::USub,
            },
            operand: boxed::<EXTENDED>(&v.operand)?,
        }
        .into(),
        r::Expr::Lambda(v) => p::ExprLambda {
            range: loc,
            args: match &v.parameters {
                Some(v) => statements::parameters_in::<EXTENDED>(v)?,
                None => Box::new(p::Arguments {
                    range: loc.into(),
                    posonlyargs: vec![],
                    args: vec![],
                    vararg: None,
                    kwonlyargs: vec![],
                    kwarg: None,
                }),
            },
            body: boxed::<EXTENDED>(&v.body)?,
        }
        .into(),
        r::Expr::If(v) => p::ExprIfExp {
            range: loc,
            test: boxed::<EXTENDED>(&v.test)?,
            body: boxed::<EXTENDED>(&v.body)?,
            orelse: boxed::<EXTENDED>(&v.orelse)?,
        }
        .into(),
        r::Expr::Dict(v) => p::ExprDict {
            range: loc,
            keys: v
                .items
                .iter()
                .map(|item| item.key.as_ref().map(expr_in::<EXTENDED>).transpose())
                .collect::<Result<_>>()?,
            values: v
                .items
                .iter()
                .map(|item| expr_in::<EXTENDED>(&item.value))
                .collect::<Result<_>>()?,
        }
        .into(),
        r::Expr::Set(v) => p::ExprSet {
            range: loc,
            elts: expressions::<EXTENDED>(&v.elts)?,
        }
        .into(),
        r::Expr::ListComp(v) => p::ExprListComp {
            range: loc,
            elt: boxed::<EXTENDED>(&v.elt)?,
            generators: comprehensions::<EXTENDED>(&v.generators)?,
        }
        .into(),
        r::Expr::SetComp(v) => p::ExprSetComp {
            range: loc,
            elt: boxed::<EXTENDED>(&v.elt)?,
            generators: comprehensions::<EXTENDED>(&v.generators)?,
        }
        .into(),
        r::Expr::DictComp(v) => p::ExprDictComp {
            range: loc,
            key: boxed::<EXTENDED>(
                v.key
                    .as_ref()
                    .ok_or_else(|| Error::new(at, "dictionary comprehension has no key"))?,
            )?,
            value: boxed::<EXTENDED>(&v.value)?,
            generators: comprehensions::<EXTENDED>(&v.generators)?,
        }
        .into(),
        r::Expr::Generator(v) => p::ExprGeneratorExp {
            range: loc,
            elt: boxed::<EXTENDED>(&v.elt)?,
            generators: comprehensions::<EXTENDED>(&v.generators)?,
        }
        .into(),
        r::Expr::Await(v) => p::ExprAwait {
            range: loc,
            value: boxed::<EXTENDED>(&v.value)?,
        }
        .into(),
        r::Expr::Yield(v) => p::ExprYield {
            range: loc,
            value: optional::<EXTENDED>(v.value.as_deref())?,
        }
        .into(),
        r::Expr::YieldFrom(v) => p::ExprYieldFrom {
            range: loc,
            value: boxed::<EXTENDED>(&v.value)?,
        }
        .into(),
        r::Expr::Compare(v) => {
            if v.operands.len() != v.ops.len() + 1 || v.ops.is_empty() {
                return Err(Error::new(
                    at,
                    "comparison operand/operator counts do not match",
                ));
            }
            p::ExprCompare {
                range: loc,
                left: boxed::<EXTENDED>(&v.operands[0])?,
                ops: v.ops.iter().copied().map(comparison).collect(),
                comparators: expressions::<EXTENDED>(&v.operands[1..])?,
            }
            .into()
        }
        r::Expr::Call(v) => p::ExprCall {
            range: loc,
            func: boxed::<EXTENDED>(&v.func)?,
            args: expressions::<EXTENDED>(&v.arguments.args)?,
            keywords: v
                .arguments
                .keywords
                .iter()
                .map(keyword::<EXTENDED>)
                .collect::<Result<_>>()?,
        }
        .into(),
        r::Expr::FString(v) => {
            let mut values = Vec::new();
            for part in v.value.iter() {
                match part {
                    r::FStringPartRef::Literal(v) => push_literal(&mut values, v.as_str(), v.range),
                    r::FStringPartRef::FString(v) => {
                        for value in formatted_elements::<EXTENDED>(&v.elements)? {
                            if let p::Expr::Constant(p::ExprConstant {
                                value: p::Constant::Str(ref text),
                                ..
                            }) = value
                            {
                                let at = ruff_text_size::TextRange::new(
                                    value.range().start().to_u32().into(),
                                    value.range().end().to_u32().into(),
                                );
                                push_literal(&mut values, text, at);
                            } else {
                                values.push(value);
                            }
                        }
                    }
                }
            }
            p::ExprJoinedStr { range: loc, values }.into()
        }
        r::Expr::TString(value) if EXTENDED => {
            // Analysis skeleton only. The extended result always carries the
            // same original range in its native-template sidecar. Consumers
            // must never execute this node with the ordinary f-string emitter.
            let mut values = Vec::new();
            for part in value.value.iter() {
                values.extend(formatted_elements::<true>(&part.elements)?);
            }
            p::ExprJoinedStr { range: loc, values }.into()
        }
        r::Expr::TString(_) => {
            return Err(Error::new(
                at,
                "PEP750 template strings need native Template/Interpolation representation; legacy JoinedStr would change their meaning",
            ));
        }
        r::Expr::StringLiteral(v) => constant(
            p::Constant::Str(v.value.to_str().into()),
            at,
            v.value.is_unicode().then(|| "u".into()),
        ),
        r::Expr::BytesLiteral(v) => {
            constant(p::Constant::Bytes(v.value.bytes().collect()), at, None)
        }
        r::Expr::NumberLiteral(v) => constant(
            match &v.value {
                r::Number::Int(value) => p::Constant::Int(integer(value, at)?),
                r::Number::Float(value) => p::Constant::Float(*value),
                r::Number::Complex { real, imag } => p::Constant::Complex {
                    real: *real,
                    imag: *imag,
                },
            },
            at,
            None,
        ),
        r::Expr::BooleanLiteral(v) => constant(p::Constant::Bool(v.value), at, None),
        r::Expr::NoneLiteral(_) => constant(p::Constant::None, at, None),
        r::Expr::EllipsisLiteral(_) => constant(p::Constant::Ellipsis, at, None),
        r::Expr::Attribute(v) => p::ExprAttribute {
            range: loc,
            value: boxed::<EXTENDED>(&v.value)?,
            attr: ident(&v.attr),
            ctx: context(v.ctx, at)?,
        }
        .into(),
        r::Expr::Subscript(v) => p::ExprSubscript {
            range: loc,
            value: boxed::<EXTENDED>(&v.value)?,
            slice: boxed::<EXTENDED>(&v.slice)?,
            ctx: context(v.ctx, at)?,
        }
        .into(),
        r::Expr::Starred(v) => p::ExprStarred {
            range: loc,
            value: boxed::<EXTENDED>(&v.value)?,
            ctx: context(v.ctx, at)?,
        }
        .into(),
        r::Expr::Name(v) => p::ExprName {
            range: loc,
            id: v.id.as_str().into(),
            ctx: context(v.ctx, at)?,
        }
        .into(),
        r::Expr::List(v) => p::ExprList {
            range: loc,
            elts: expressions::<EXTENDED>(&v.elts)?,
            ctx: context(v.ctx, at)?,
        }
        .into(),
        r::Expr::Tuple(v) => p::ExprTuple {
            range: loc,
            elts: expressions::<EXTENDED>(&v.elts)?,
            ctx: context(v.ctx, at)?,
        }
        .into(),
        r::Expr::Slice(v) => p::ExprSlice {
            range: loc,
            lower: optional::<EXTENDED>(v.lower.as_deref())?,
            upper: optional::<EXTENDED>(v.upper.as_deref())?,
            step: optional::<EXTENDED>(v.step.as_deref())?,
        }
        .into(),
        r::Expr::IpyEscapeCommand(_) => {
            return Err(Error::new(
                at,
                "IPython escape expressions are not Python source syntax",
            ));
        }
    })
}

pub fn pattern_in<const EXTENDED: bool>(value: &r::Pattern) -> Result<p::Pattern> {
    let loc = range(value.range());
    Ok(match value {
        r::Pattern::MatchValue(v) => p::PatternMatchValue {
            range: loc,
            value: boxed::<EXTENDED>(&v.value)?,
        }
        .into(),
        r::Pattern::MatchSingleton(v) => p::PatternMatchSingleton {
            range: loc,
            value: match v.value {
                r::Singleton::None => p::Constant::None,
                r::Singleton::True => p::Constant::Bool(true),
                r::Singleton::False => p::Constant::Bool(false),
            },
        }
        .into(),
        r::Pattern::MatchSequence(v) => p::PatternMatchSequence {
            range: loc,
            patterns: v
                .patterns
                .iter()
                .map(pattern_in::<EXTENDED>)
                .collect::<Result<_>>()?,
        }
        .into(),
        r::Pattern::MatchMapping(v) => p::PatternMatchMapping {
            range: loc,
            keys: expressions::<EXTENDED>(&v.keys)?,
            patterns: v
                .patterns
                .iter()
                .map(pattern_in::<EXTENDED>)
                .collect::<Result<_>>()?,
            rest: v.rest.as_ref().map(ident),
        }
        .into(),
        r::Pattern::MatchClass(v) => p::PatternMatchClass {
            range: loc,
            cls: boxed::<EXTENDED>(&v.cls)?,
            patterns: v
                .arguments
                .patterns
                .iter()
                .map(pattern_in::<EXTENDED>)
                .collect::<Result<_>>()?,
            kwd_attrs: v
                .arguments
                .keywords
                .iter()
                .map(|v| ident(&v.attr))
                .collect(),
            kwd_patterns: v
                .arguments
                .keywords
                .iter()
                .map(|v| pattern_in::<EXTENDED>(&v.pattern))
                .collect::<Result<_>>()?,
        }
        .into(),
        r::Pattern::MatchStar(v) => p::PatternMatchStar {
            range: loc,
            name: v.name.as_ref().map(ident),
        }
        .into(),
        r::Pattern::MatchAs(v) => p::PatternMatchAs {
            range: loc,
            pattern: v
                .pattern
                .as_deref()
                .map(pattern_in::<EXTENDED>)
                .transpose()?
                .map(Box::new),
            name: v.name.as_ref().map(ident),
        }
        .into(),
        r::Pattern::MatchOr(v) => p::PatternMatchOr {
            range: loc,
            patterns: v
                .patterns
                .iter()
                .map(pattern_in::<EXTENDED>)
                .collect::<Result<_>>()?,
        }
        .into(),
    })
}

/// A lossless borrowed plan for future native PEP750 lowering. It deliberately
/// retains interpolation syntax and does not pretend a Template is a str.
pub struct TemplatePlan<'a> {
    pub range: TextRange,
    pub literals: Vec<String>,
    pub interpolations: Vec<InterpolationPlan<'a>>,
}
pub struct InterpolationPlan<'a> {
    pub range: TextRange,
    pub original: &'a str,
    pub expression: &'a r::Expr,
    pub debug_text: Option<&'a str>,
    pub conversion: r::ConversionFlag,
    pub format_spec: Option<&'a r::InterpolatedStringFormatSpec>,
}
pub fn template_plan<'a>(value: &'a r::ExprTString, source: &'a str) -> Result<TemplatePlan<'a>> {
    let mut literals = vec![String::new()];
    let mut interpolations = Vec::new();
    for part in value.value.iter() {
        for element in part.elements.iter() {
            match element {
                r::InterpolatedStringElement::Literal(v) => {
                    literals.last_mut().unwrap().push_str(&v.value)
                }
                r::InterpolatedStringElement::Interpolation(v) => {
                    if let Some(debug) = &v.debug_text {
                        literals.last_mut().unwrap().push_str(debug.as_str());
                    }
                    let original = source
                        .get(v.range.start().to_usize()..v.range.end().to_usize())
                        .ok_or_else(|| {
                            Error::new(
                                v.range,
                                "template interpolation range is outside original source",
                            )
                        })?;
                    interpolations.push(InterpolationPlan {
                        range: v.range,
                        original,
                        expression: &v.expression,
                        debug_text: v.debug_text.as_ref().map(|v| v.as_str()),
                        conversion: v.conversion,
                        format_spec: v.format_spec.as_deref(),
                    });
                    literals.push(String::new());
                }
            }
        }
    }
    Ok(TemplatePlan {
        range: value.range,
        literals,
        interpolations,
    })
}

#[derive(Debug)]
pub struct ConvertedModule {
    /// Analysis/codegen AST. TString-shaped JoinedStr nodes require sidecars.
    pub body: p::Mod,
    /// File-local original byte ranges. A caller combining modules must retain
    /// the source-module identity as well as these coordinates.
    pub templates: std::collections::BTreeMap<(u32, u32), NativeTemplatePlan>,
}
#[derive(Debug)]
pub struct NativeTemplatePlan {
    pub range: TextRange,
    pub strings: Vec<String>,
    pub interpolations: Vec<NativeInterpolationPlan>,
}
#[derive(Debug)]
pub struct NativeInterpolationPlan {
    pub range: TextRange,
    /// Evaluate once and store the resulting value. Do not convert or format.
    pub value: p::Expr,
    pub expression: String,
    pub source_expression: String,
    pub conversion: Option<char>,
    /// Evaluate this nested JoinedStr immediately. It formats only nested
    /// format-spec expressions, never the interpolation's original value.
    pub format_spec: Option<p::Expr>,
}

fn interpolation_expression_text(
    value: &r::InterpolatedElement,
    tokens: &r::token::Tokens,
    source: &str,
) -> Result<String> {
    use r::token::TokenKind as T;
    let start = value.range.start().to_u32() + 1;
    let mut depth = 0usize;
    for token in tokens.iter().filter(|token| {
        token.range().start() > value.range.start() && token.range().end() <= value.range.end()
    }) {
        if depth == 0
            && matches!(
                token.kind(),
                T::Equal | T::Exclamation | T::Colon | T::Rbrace
            )
        {
            return source
                .get(start as usize..token.range().start().to_usize())
                .map(str::to_owned)
                .ok_or_else(|| {
                    Error::new(
                        value.range,
                        "interpolation expression range is outside source",
                    )
                });
        }
        match token.kind() {
            T::Lpar | T::Lsqb | T::Lbrace => depth += 1,
            T::Rpar | T::Rsqb | T::Rbrace => {
                depth = depth.checked_sub(1).ok_or_else(|| {
                    Error::new(token.range(), "unbalanced interpolation delimiter")
                })?;
            }
            _ => {}
        }
    }
    Err(Error::new(
        value.range,
        "interpolation expression boundary was not found in original tokens",
    ))
}

fn native_template_plan(
    value: &r::ExprTString,
    tokens: &r::token::Tokens,
    source: &str,
) -> Result<NativeTemplatePlan> {
    let mut strings = vec![String::new()];
    let mut interpolations = Vec::new();
    for part in value.value.iter() {
        for element in part.elements.iter() {
            match element {
                r::InterpolatedStringElement::Literal(value) => {
                    strings.last_mut().unwrap().push_str(&value.value)
                }
                r::InterpolatedStringElement::Interpolation(value) => {
                    if let Some(debug) = &value.debug_text {
                        strings
                            .last_mut()
                            .unwrap()
                            .push_str(&python_expression_text(debug.as_str()));
                    }
                    let conversion = if value.debug_text.is_some()
                        && value.format_spec.is_none()
                        && value.conversion == r::ConversionFlag::None
                    {
                        Some('r')
                    } else {
                        value.conversion.to_char()
                    };
                    let format_spec = value
                        .format_spec
                        .as_ref()
                        .map(|spec| {
                            Ok::<_, Error>(
                                p::ExprJoinedStr {
                                    range: range(spec.range),
                                    values: formatted_elements::<true>(&spec.elements)?,
                                }
                                .into(),
                            )
                        })
                        .transpose()?;
                    let source_expression = interpolation_expression_text(value, tokens, source)?;
                    interpolations.push(NativeInterpolationPlan {
                        range: value.range,
                        value: expr_in::<true>(&value.expression)?,
                        expression: python_expression_text(&source_expression),
                        source_expression,
                        conversion,
                        format_spec,
                    });
                    strings.push(String::new());
                }
            }
        }
    }
    Ok(NativeTemplatePlan {
        range: value.range,
        strings,
        interpolations,
    })
}

/// The only entry that permits a TString analysis skeleton. Returning both
/// pieces together makes the required native lowering explicit; the ordinary
/// parse entry continues to reject template strings with a source location.
pub fn from_parsed_extended(
    parsed: &ruff_python_parser::Parsed<r::Mod>,
    source: &str,
    type_comments: bool,
) -> Result<ConvertedModule> {
    validate_parsed(parsed, source, type_comments)?;
    struct Collector<'a> {
        source: &'a str,
        tokens: &'a r::token::Tokens,
        plans: std::collections::BTreeMap<(u32, u32), NativeTemplatePlan>,
        error: Option<Error>,
    }
    impl<'a> r::visitor::Visitor<'a> for Collector<'_> {
        fn visit_expr(&mut self, expr: &'a r::Expr) {
            if self.error.is_some() {
                return;
            }
            if let r::Expr::TString(value) = expr {
                match native_template_plan(value, self.tokens, self.source) {
                    Ok(plan) => {
                        self.plans.insert(
                            (value.range.start().to_u32(), value.range.end().to_u32()),
                            plan,
                        );
                    }
                    Err(error) => {
                        self.error = Some(error);
                        return;
                    }
                }
            }
            r::visitor::walk_expr(self, expr);
        }
    }
    use r::visitor::Visitor;
    let mut collector = Collector {
        source,
        tokens: parsed.tokens(),
        plans: Default::default(),
        error: None,
    };
    match parsed.syntax() {
        r::Mod::Module(module) => {
            for stmt in &module.body {
                collector.visit_stmt(stmt);
            }
        }
        r::Mod::Expression(module) => collector.visit_expr(&module.body),
    }
    if let Some(error) = collector.error {
        return Err(error);
    }
    let mut body = statements::module_in::<true>(parsed.syntax())?;
    normalize_definition_ranges(&mut body, parsed.tokens())?;
    Ok(ConvertedModule {
        body,
        templates: collector.plans,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parsed(source: &str) -> ruff_python_parser::Parsed<r::Mod> {
        ruff_python_parser::parse_unchecked(
            source,
            ruff_python_parser::ParseOptions::from(ruff_python_parser::Mode::Module)
                .with_target_version(r::PythonVersion::PY314),
        )
    }
    #[test]
    fn surrogate_literals_fail_at_original_escape_without_rejecting_raw_bytes_or_escaped_backslashes()
     {
        for source in [r#"'\ud800'"#, r#"'\U0000dfff'"#, r#"f'\ud800{value}'"#] {
            let tree = parsed(source);
            assert!(tree.has_no_syntax_errors());
            let error = from_parsed(&tree, source, false).unwrap_err();
            assert!(error.message.contains("lone-surrogate"));
            assert!(
                source[error.range.start().to_usize()..error.range.end().to_usize()]
                    .starts_with('\\')
            );
        }
        for source in [
            r#"r'\ud800'"#,
            r#"b'\ud800'"#,
            r#"'\\ud800'"#,
            r#"rf'\ud800{value}'"#,
        ] {
            assert!(
                from_parsed(&parsed(source), source, false).is_ok(),
                "{source}"
            );
        }
    }
    #[test]
    fn type_comments_default_to_legacy_false_and_true_is_not_silently_discarded() {
        let source = "value=1 # type: int\n# type: ignore[attr-defined]\n";
        let tree = parsed(source);
        assert!(from_parsed(&tree, source, false).is_ok());
        let error = from_parsed(&tree, source, true).unwrap_err();
        assert_eq!(
            &source[error.range.start().to_usize()..error.range.end().to_usize()],
            "# type: int"
        );
    }
    #[test]
    fn template_plan_retains_expressions_raw_syntax_and_formats_without_faking_a_string() {
        let source = r#"t"a{value!r:>{width}}b{x=}c" t"end""#;
        let tree = parsed(source);
        assert!(tree.has_no_syntax_errors());
        let r::Mod::Module(module) = tree.syntax() else {
            panic!()
        };
        let r::Stmt::Expr(stmt) = &module.body[0] else {
            panic!()
        };
        let r::Expr::TString(template) = &*stmt.value else {
            panic!()
        };
        let plan = template_plan(template, source).unwrap();
        assert_eq!(plan.range, template.range);
        assert_eq!(plan.literals, vec!["a", "bx=", "cend"]);
        assert_eq!(plan.interpolations.len(), 2);
        let first = &plan.interpolations[0];
        assert_eq!(first.original, "{value!r:>{width}}");
        assert_eq!(
            &source[first.expression.range().start().to_usize()
                ..first.expression.range().end().to_usize()],
            "value"
        );
        assert!(first.format_spec.is_some());
        assert_eq!(first.conversion, r::ConversionFlag::Repr);
        assert!(first.debug_text.is_none());
        assert_eq!(first.range.start().to_usize(), 3);
        assert_eq!(plan.interpolations[1].debug_text, Some("x="));
        assert!(
            from_parsed(&tree, source, false)
                .unwrap_err()
                .message
                .contains("Template/Interpolation")
        );
    }
    #[test]
    fn all_eight_pattern_variants_are_explicitly_preserved() {
        let source = "match value:\n case 1|2 as x: pass\n case None: pass\n case [x,*rest]: pass\n case {'k': x, **rest}: pass\n case C(x,key=y): pass\n";
        let converted = from_parsed(&parsed(source), source, false).unwrap();
        let p::Mod::Module(module) = converted else {
            panic!()
        };
        let p::Stmt::Match(stmt) = &module.body[0] else {
            panic!()
        };
        let mut pending = stmt.cases.iter().map(|c| &c.pattern).collect::<Vec<_>>();
        let mut names = std::collections::HashSet::new();
        while let Some(pattern) = pending.pop() {
            match pattern {
                p::Pattern::MatchValue(_) => {
                    names.insert("value");
                }
                p::Pattern::MatchSingleton(_) => {
                    names.insert("singleton");
                }
                p::Pattern::MatchSequence(v) => {
                    names.insert("sequence");
                    pending.extend(&v.patterns);
                }
                p::Pattern::MatchMapping(v) => {
                    names.insert("mapping");
                    pending.extend(&v.patterns);
                }
                p::Pattern::MatchClass(v) => {
                    names.insert("class");
                    pending.extend(&v.patterns);
                    pending.extend(&v.kwd_patterns);
                }
                p::Pattern::MatchStar(_) => {
                    names.insert("star");
                }
                p::Pattern::MatchAs(v) => {
                    names.insert("as");
                    pending.extend(v.pattern.as_deref());
                }
                p::Pattern::MatchOr(v) => {
                    names.insert("or");
                    pending.extend(&v.patterns);
                }
            }
        }
        assert_eq!(names.len(), 8);
    }

    #[test]
    fn extended_templates_preserve_expression_text_debug_rules_and_independent_spec_ast() {
        for (source, expression, conversion, strings) in [
            (r#"t'{ x }'"#, " x ", None, vec!["", ""]),
            (r#"t'{ x = }'"#, " x ", Some('r'), vec![" x = ", ""]),
            (r#"t'{(value)}'"#, "(value)", None, vec!["", ""]),
            (r#"t'{x=:>6}'"#, "x", None, vec!["x=", ""]),
            (r#"t'{x!a:>{width}}'"#, "x", Some('a'), vec!["", ""]),
            ("t'{(1 #comment\n+2)}'", "(1 \n+2)", None, vec!["", ""]),
        ] {
            let tree = parsed(source);
            let converted = from_parsed_extended(&tree, source, false).unwrap();
            assert_eq!(converted.templates.len(), 1);
            let plan = converted.templates.values().next().unwrap();
            assert_eq!(plan.strings, strings);
            let interpolation = &plan.interpolations[0];
            assert_eq!(interpolation.expression, expression);
            assert_eq!(interpolation.conversion, conversion);
            assert_eq!(plan.range, tree.syntax().range());
            assert!(from_parsed(&tree, source, false).is_err());
        }
        let source = "t'{value_call()!r:>{width_call()}}'";
        let converted = from_parsed_extended(&parsed(source), source, false).unwrap();
        let interpolation = &converted.templates.values().next().unwrap().interpolations[0];
        assert!(matches!(interpolation.value, p::Expr::Call(_)));
        let Some(p::Expr::JoinedStr(spec)) = &interpolation.format_spec else {
            panic!()
        };
        assert!(spec.values.iter().any(|value|matches!(value,p::Expr::FormattedValue(value)if matches!(&*value.value,p::Expr::Call(_)))));
        assert_eq!(interpolation.expression, "value_call()");
    }

    #[test]
    fn nested_templates_have_separate_sidecars_and_skeleton_exposes_free_names() {
        let source = r#"rt'\n{t"{free_name}"}'"#;
        let tree = parsed(source);
        let converted = from_parsed_extended(&tree, source, false).unwrap();
        assert_eq!(converted.templates.len(), 2);
        let outer = converted.templates.values().next().unwrap();
        assert_eq!(outer.strings, vec!["\\n", ""]);
        assert_eq!(outer.interpolations[0].expression, r#"t"{free_name}""#);
        let inner = converted.templates.values().last().unwrap();
        assert_eq!(inner.interpolations[0].expression, "free_name");
        let p::Mod::Module(module) = converted.body else {
            panic!()
        };
        let p::Stmt::Expr(stmt) = &module.body[0] else {
            panic!()
        };
        let p::Expr::JoinedStr(outer) = &*stmt.value else {
            panic!()
        };
        let p::Expr::FormattedValue(value) = &outer.values[1] else {
            panic!()
        };
        let p::Expr::JoinedStr(inner) = &*value.value else {
            panic!()
        };
        let p::Expr::FormattedValue(value) = &inner.values[0] else {
            panic!()
        };
        let p::Expr::Name(name) = &*value.value else {
            panic!()
        };
        assert_eq!(name.id.as_str(), "free_name");
    }
}

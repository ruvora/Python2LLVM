//! Structural constructors for the pinned rustc AST API.

use rustc_ast::ast::{
    AngleBracketedArg, AngleBracketedArgs, BinOpKind, BindingMode, Block, BlockCheckMode,
    BorrowKind, DUMMY_NODE_ID, Defaultness, Expr, ExprKind, Fn, FnDecl, FnHeader, FnRetTy, FnSig,
    GenericArg, GenericArgs, Generics, Item, ItemKind, Local, LocalKind, MethodCall, Mutability,
    Param, Pat, PatKind, Path, PathSegment, Stmt, StmtKind, Ty, TyKind, UnOp, Visibility,
    VisibilityKind,
};
use rustc_ast::token;
use rustc_span::{Ident, Span, Spanned, Symbol};

pub fn expr(kind: ExprKind, span: Span) -> Box<Expr> {
    Box::new(Expr {
        id: DUMMY_NODE_ID,
        kind,
        span,
        attrs: Default::default(),
        tokens: None,
    })
}

pub fn path(name: &str, span: Span) -> Path {
    let segments = name
        .split("::")
        .enumerate()
        .map(|(index, segment)| {
            if index == 0 && segment.is_empty() {
                PathSegment::path_root(span)
            } else {
                PathSegment::from_ident(Ident::new(Symbol::intern(segment), span))
            }
        })
        .collect();
    Path { span, segments }
}

pub fn name(name: &str, span: Span) -> Box<Expr> {
    expr(ExprKind::Path(None, path(name, span)), span)
}

pub fn ty_path(name: &str, arguments: Vec<Box<Ty>>, span: Span) -> Box<Ty> {
    let mut path = path(name, span);
    if !arguments.is_empty() {
        let arguments = arguments
            .into_iter()
            .map(|ty| AngleBracketedArg::Arg(GenericArg::Type(ty)))
            .collect();
        path.segments
            .last_mut()
            .expect("type path is nonempty")
            .args = Some(Box::new(GenericArgs::AngleBracketed(AngleBracketedArgs {
            span,
            args: arguments,
        })));
    }
    Box::new(Ty {
        id: DUMMY_NODE_ID,
        kind: TyKind::Path(None, path),
        span,
    })
}

pub fn unit(span: Span) -> Box<Expr> {
    expr(ExprKind::Tup(Default::default()), span)
}

pub fn lit_int(value: i64, span: Span) -> Box<Expr> {
    let literal = token::Lit::new(
        token::LitKind::Integer,
        Symbol::intern(&value.unsigned_abs().to_string()),
        Some(Symbol::intern("i64")),
    );
    let literal = expr(ExprKind::Lit(literal), span);
    if value < 0 {
        expr(ExprKind::Unary(UnOp::Neg, literal), span)
    } else {
        literal
    }
}

pub fn lit_float(value: f64, span: Span) -> Box<Expr> {
    if value.is_nan() {
        return name("f64::NAN", span);
    }
    if value.is_infinite() {
        return name(
            if value.is_sign_negative() {
                "f64::NEG_INFINITY"
            } else {
                "f64::INFINITY"
            },
            span,
        );
    }
    let literal = token::Lit::new(
        token::LitKind::Float,
        Symbol::intern(&value.abs().to_string()),
        Some(Symbol::intern("f64")),
    );
    let literal = expr(ExprKind::Lit(literal), span);
    if value.is_sign_negative() {
        expr(ExprKind::Unary(UnOp::Neg, literal), span)
    } else {
        literal
    }
}

pub fn lit_str(value: &str, span: Span) -> Box<Expr> {
    let literal = token::Lit::new(
        token::LitKind::Str,
        Symbol::intern(&value.escape_default().to_string()),
        None,
    );
    expr(ExprKind::Lit(literal), span)
}

pub fn lit_bool(value: bool, span: Span) -> Box<Expr> {
    let literal = token::Lit::new(
        token::LitKind::Bool,
        Symbol::intern(if value { "true" } else { "false" }),
        None,
    );
    expr(ExprKind::Lit(literal), span)
}

pub fn call(function: &str, arguments: Vec<Box<Expr>>, span: Span) -> Box<Expr> {
    expr(ExprKind::Call(name(function, span), arguments.into()), span)
}

pub fn method(
    receiver: Box<Expr>,
    method: &str,
    arguments: Vec<Box<Expr>>,
    span: Span,
) -> Box<Expr> {
    let call = MethodCall {
        seg: PathSegment::from_ident(Ident::new(Symbol::intern(method), span)),
        receiver,
        args: arguments.into(),
        span,
    };
    expr(ExprKind::MethodCall(Box::new(call)), span)
}

pub fn borrow(value: Box<Expr>, span: Span) -> Box<Expr> {
    expr(
        ExprKind::AddrOf(BorrowKind::Ref, Mutability::Not, value),
        span,
    )
}

pub fn try_expr(value: Box<Expr>, span: Span) -> Box<Expr> {
    expr(ExprKind::Try(value), span)
}

pub fn binary(operator: BinOpKind, left: Box<Expr>, right: Box<Expr>, span: Span) -> Box<Expr> {
    expr(
        ExprKind::Binary(
            Spanned {
                node: operator,
                span,
            },
            left,
            right,
        ),
        span,
    )
}

pub fn stmt(value: Box<Expr>, span: Span) -> Stmt {
    Stmt {
        id: DUMMY_NODE_ID,
        kind: StmtKind::Semi(value),
        span,
    }
}

pub fn block(statements: Vec<Stmt>, span: Span) -> Box<Block> {
    Box::new(Block {
        stmts: statements.into(),
        id: DUMMY_NODE_ID,
        rules: BlockCheckMode::Default,
        span,
    })
}

pub fn block_expr(mut statements: Vec<Stmt>, tail: Option<Box<Expr>>, span: Span) -> Box<Expr> {
    if let Some(tail) = tail {
        statements.push(Stmt {
            id: DUMMY_NODE_ID,
            span: tail.span,
            kind: StmtKind::Expr(tail),
        });
    }
    expr(ExprKind::Block(block(statements, span), None), span)
}

pub fn binding(
    name: &str,
    ty: Option<Box<Ty>>,
    initial_value: Option<Box<Expr>>,
    span: Span,
) -> Stmt {
    let local = Local {
        id: DUMMY_NODE_ID,
        super_: None,
        pat: pattern(name, true, span),
        colon_sp: ty.as_ref().map(|_| span),
        ty,
        kind: initial_value.map_or(LocalKind::Decl, LocalKind::Init),
        span,
        attrs: Default::default(),
        tokens: None,
    };
    Stmt {
        id: DUMMY_NODE_ID,
        kind: StmtKind::Let(Box::new(local)),
        span,
    }
}

pub fn assign(left: Box<Expr>, right: Box<Expr>, span: Span) -> Box<Expr> {
    expr(ExprKind::Assign(left, right, span), span)
}

pub fn function(
    name: &str,
    arguments: Vec<(String, Box<Ty>)>,
    return_ty: Box<Ty>,
    body: Box<Block>,
    span: Span,
) -> Box<Item> {
    let parameters = arguments
        .into_iter()
        .map(|(name, ty)| Param {
            attrs: Default::default(),
            ty,
            pat: pattern(&name, true, span),
            id: DUMMY_NODE_ID,
            span,
            is_placeholder: false,
            has_const_keyword: false,
        })
        .collect();
    let function = Fn {
        defaultness: Defaultness::Implicit,
        ident: Ident::new(Symbol::intern(name), span),
        generics: Generics {
            span,
            ..Generics::default()
        },
        sig: FnSig {
            header: FnHeader::default(),
            decl: Box::new(FnDecl {
                inputs: parameters,
                output: FnRetTy::Ty(return_ty),
            }),
            span,
        },
        contract: None,
        define_opaque: None,
        body: Some(body),
        eii_impl: None,
    };
    item(ItemKind::Fn(Box::new(function)), span)
}

pub fn item(kind: ItemKind, span: Span) -> Box<Item> {
    Box::new(Item {
        attrs: Default::default(),
        id: DUMMY_NODE_ID,
        span,
        vis: Visibility {
            kind: VisibilityKind::Inherited,
            span,
        },
        kind,
        tokens: None,
    })
}

pub fn pattern(name: &str, mutable: bool, span: Span) -> Box<Pat> {
    Box::new(Pat {
        id: DUMMY_NODE_ID,
        kind: PatKind::Ident(
            if mutable {
                BindingMode::MUT
            } else {
                BindingMode::NONE
            },
            Ident::new(Symbol::intern(name), span),
            None,
        ),
        span,
    })
}

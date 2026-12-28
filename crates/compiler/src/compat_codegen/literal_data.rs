//! Large pure literals use typed Rust constant data instead of thousands of
//! simultaneously live generated local variables and their unwind paths.
use super::*;
enum Literal {
    None,Bool(bool),Integer(String),Float(f64),Text(String),Bytes(Vec<u8>),
    List(Vec<Literal>),Tuple(Vec<Literal>),Set(Vec<Literal>),Dictionary(Vec<(Literal,Literal)>),
}
impl Literal {
    fn count(&self)->usize {
        1+match self {
            Self::List(v)|Self::Tuple(v)|Self::Set(v)=>v.iter().map(Self::count).sum(),
            Self::Dictionary(v)=>v.iter().map(|(k,v)|k.count()+v.count()).sum(),
            Self::Bytes(v)=>v.len(),_=>0,
        }
    }
    fn parse(value:&p::Expr,depth:usize)->Option<Self> {
        if depth>64 {return None;}
        Some(match value {
            p::Expr::Constant(node)=>match &node.value {
                p::Constant::None=>Self::None,p::Constant::Bool(v)=>Self::Bool(*v),
                p::Constant::Int(v)=>Self::Integer(v.to_string()),p::Constant::Float(v)=>Self::Float(*v),
                p::Constant::Str(v)=>Self::Text(v.clone()),p::Constant::Bytes(v)=>Self::Bytes(v.clone()),_=>return None,
            },
            p::Expr::UnaryOp(node)=>{
                let child=Self::parse(&node.operand,depth+1)?;
                match (node.op,child) {
                    (p::UnaryOp::USub,Self::Integer(v))=>Self::Integer(if let Some(v)=v.strip_prefix('-'){v.to_owned()}else if v=="0"{v}else{format!("-{v}")}),
                    (p::UnaryOp::USub,Self::Float(v))=>Self::Float(-v),
                    (p::UnaryOp::UAdd,v @ (Self::Integer(_)|Self::Float(_)))=>v,
                    _=>return None,
                }
            }
            p::Expr::List(node)=>Self::List(node.elts.iter().map(|v|Self::parse(v,depth+1)).collect::<Option<_>>()?),
            p::Expr::Tuple(node)=>Self::Tuple(node.elts.iter().map(|v|Self::parse(v,depth+1)).collect::<Option<_>>()?),
            p::Expr::Set(node)=>Self::Set(node.elts.iter().map(|v|Self::parse(v,depth+1)).collect::<Option<_>>()?),
            p::Expr::Dict(node)=>Self::Dictionary(node.keys.iter().zip(&node.values).map(|(k,v)|Some((Self::parse(k.as_ref()?,depth+1)?,Self::parse(v,depth+1)?))).collect::<Option<_>>()?),
            _=>return None,
        })
    }
    fn emit(&self,span:Span)->Box<r::Expr> {
        let variant=|name:&str,args:Vec<Box<r::Expr>>|b::call(&path(&format!("NativeLiteral::{name}")),args,span);
        let array=|items:Vec<Box<r::Expr>>|b::borrow(b::expr(r::ExprKind::Array(items.into()),span),span);
        match self {
            Self::None=>b::name(&path("NativeLiteral::None"),span),
            Self::Bool(v)=>variant("Bool",vec![b::lit_bool(*v,span)]),
            Self::Integer(v)=>variant("Integer",vec![b::lit_str(v,span)]),
            Self::Float(v)=>variant("FloatBits",vec![b::expr(r::ExprKind::Cast(b::lit_int(v.to_bits() as i64,span),b::ty_path("u64",vec![],span)),span)]),
            Self::Text(v)=>variant("Text",vec![b::lit_str(v,span)]),
            Self::Bytes(v)=>variant("Bytes",vec![array(v.iter().map(|v|b::expr(r::ExprKind::Cast(b::lit_int(i64::from(*v),span),b::ty_path("u8",vec![],span)),span)).collect())]),
            Self::List(v)|Self::Tuple(v)|Self::Set(v)=>variant(match self{Self::List(_)=>"List",Self::Tuple(_)=>"Tuple",_=>"Set"},vec![array(v.iter().map(|v|v.emit(span)).collect())]),
            Self::Dictionary(v)=>variant("Dictionary",vec![array(v.iter().map(|(k,v)|b::expr(r::ExprKind::Tup(vec![k.emit(span),v.emit(span)].into()),span)).collect())]),
        }
    }
}
impl Generator {
    pub(super) fn literal_data_expression(&mut self,value:&p::Expr)->Result<Option<Box<r::Expr>>,String> {
        // Scalars have no generated-local explosion. Avoid analyzing arbitrary
        // callable bodies or comprehensions as literal candidates.
        if !matches!(value,p::Expr::List(_)|p::Expr::Tuple(_)|p::Expr::Set(_)|p::Expr::Dict(_)) {return Ok(None);}
        if std::env::var_os("PYRUSTC_COMPAT_LITERAL_DATA").is_some_and(|v|v=="0") {return Ok(None);}
        let Some(data)=Literal::parse(value,0) else{return Ok(None)};
        if data.count()<128 {return Ok(None);}
        let span=self.span(value);
        Ok(Some(b::try_expr(b::method(b::name("heap",span),"literal_value",vec![b::borrow(data.emit(span),span)],span),span)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pure_data_keeps_signed_scalars_and_rejects_calls_and_starred_inputs() {
        for (source,pure) in [("(-0.0, -12, +3, b'x', None)",true),("[1, f()]",false),("{1:2, **other}",false),("(*other,)",false)] {
            let suite=crate::compat_parser::parse_suite(source,"literal.py").unwrap();
            let p::Stmt::Expr(node)=&suite.body[0]else{panic!("expression")};
            assert_eq!(Literal::parse(&node.value,0).is_some(),pure);
        }
    }
}

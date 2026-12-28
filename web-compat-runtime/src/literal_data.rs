//! Typed constant data, materialized by native constructors. This contains no
//! Python expressions, operators, callable bodies, or executable instructions.
use crate::*;

#[derive(Clone, Copy, Debug)]
pub enum NativeLiteral {
    None,
    Bool(bool),
    Integer(&'static str),
    FloatBits(u64),
    Text(&'static str),
    Bytes(&'static [u8]),
    List(&'static [NativeLiteral]),
    Tuple(&'static [NativeLiteral]),
    Set(&'static [NativeLiteral]),
    Dictionary(&'static [(NativeLiteral, NativeLiteral)]),
}
struct OwnedLiteral { value: Value, _root: RootGuard }
impl Heap {
    /// Like list/tuple allocation, the returned value is unrooted. Generated
    /// code installs its ordinary root before any subsequent callback or GC.
    pub fn literal_value(&self, literal:&NativeLiteral)->RuntimeResult<Value> {
        Ok(self.construct_literal(literal,0)?.value)
    }
    fn construct_literal(&self,literal:&NativeLiteral,depth:usize)->RuntimeResult<OwnedLiteral> {
        if depth>512 {return Err(RuntimeError::Unsupported("native literal data exceeds its nesting limit"));}
        let value=match literal {
            NativeLiteral::None=>Value::None,
            NativeLiteral::Bool(value)=>Value::Bool(*value),
            NativeLiteral::Integer(value)=>Value::Int(value.parse().map_err(|_|RuntimeError::ValueError("invalid native integer literal data".into()))?),
            NativeLiteral::FloatBits(value)=>Value::Float(f64::from_bits(*value)),
            NativeLiteral::Text(value)=>Value::from(*value),
            NativeLiteral::Bytes(value)=>Value::from(value.to_vec()),
            NativeLiteral::List(data)|NativeLiteral::Tuple(data)|NativeLiteral::Set(data)=>{
                let children=data.iter().map(|value|self.construct_literal(value,depth+1)).collect::<RuntimeResult<Vec<_>>>()?;
                let values=children.iter().map(|value|value.value.clone()).collect();
                let handle=match literal {
                    NativeLiteral::List(_)=>self.list(values)?,
                    NativeLiteral::Tuple(_)=>self.tuple(values)?,
                    _=>self.set_from_values(values)?,
                };
                let value=Value::Object(handle);
                let root=self.root(value.clone())?;
                return Ok(OwnedLiteral{value,_root:root});
            }
            NativeLiteral::Dictionary(data)=>{
                // Existing literal lowering evaluates the key/value run before
                // insertion. Preserve that order and keep all children rooted.
                let handle=self.dict()?;
                let value=Value::Object(handle);
                let root=self.root(value.clone())?;
                let children=data.iter().map(|(key,value)|Ok((self.construct_literal(key,depth+1)?,self.construct_literal(value,depth+1)?))).collect::<RuntimeResult<Vec<_>>>()?;
                for (key,value) in &children {self.dict_set(handle,key.value.clone(),value.value.clone())?;}
                return Ok(OwnedLiteral{value,_root:root});
            }
        };
        let root=self.root(value.clone())?;
        Ok(OwnedLiteral{value,_root:root})
    }
}

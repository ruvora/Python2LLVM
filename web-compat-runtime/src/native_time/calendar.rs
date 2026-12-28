//! Calendar conversion through the operating system's native C time ABI.
use crate::*;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::sync::Mutex;
static CALENDAR:Mutex<()>=Mutex::new(());
#[repr(C)]
#[derive(Default)]
struct Tm {
    sec:i32,min:i32,hour:i32,mday:i32,mon:i32,year:i32,wday:i32,yday:i32,isdst:i32,
    #[cfg(unix)] offset:std::ffi::c_long,
    #[cfg(unix)] zone:*const std::ffi::c_char,
}
#[cfg(windows)]
#[link(name="msvcrt")]
unsafe extern "C" {
    fn _gmtime64_s(out:*mut Tm,input:*const i64)->i32;
    fn _localtime64_s(out:*mut Tm,input:*const i64)->i32;
    fn wcsftime(out:*mut u16,size:usize,format:*const u16,time:*const Tm)->usize;
}
#[cfg(unix)]
unsafe extern "C" {
    fn gmtime_r(input:*const i64,out:*mut Tm)->*mut Tm;
    fn localtime_r(input:*const i64,out:*mut Tm)->*mut Tm;
}
fn timestamp(heap:&Heap,value:Option<&Value>)->RuntimeResult<i64>{
    let value=match value{None|Some(Value::None)=>return Ok((super::wall_nanoseconds()/BigInt::from(1_000_000_000i64)).to_i64().expect("native system clock fits time_t")),Some(v)=>v.clone()};
    let value=if let Some(n)=heap.native_integer(&value)?{Value::Int(n)}else{value};
    match value{
        Value::Float(v)=>{
            if v.is_nan(){return Err(RuntimeError::ValueError("Invalid value NaN (not a number)".into()));}
            if !v.is_finite() || v < i64::MIN as f64 || v >= -(i64::MIN as f64){return Err(RuntimeError::OverflowError("timestamp out of range for platform time_t".into()));}
            Ok(v.floor() as i64)
        }
        Value::Int(v)=>v.to_i64().ok_or_else(||RuntimeError::OverflowError("timestamp out of range for platform time_t".into())),
        Value::Bool(v)=>Ok(i64::from(v)),
        value=>{
            if let Some(v)=invoke_special(heap,&value,"__index__",&[])?{match v.get()?{
                Value::Int(n)=>return n.to_i64().ok_or_else(||RuntimeError::OverflowError("timestamp out of range for platform time_t".into())),
                Value::Bool(_)=>return Err(RuntimeError::Unsupported("deprecated bool return from __index__")),
                other=>return Err(RuntimeError::TypeError(format!("__index__ returned non-int (type {})",heap.type_metadata(heap.type_of(&other)?)?.name))),
            }}
            Err(RuntimeError::TypeError(format!("'{}' object cannot be interpreted as an integer",heap.type_metadata(heap.type_of(&value)?)?.name)))
        }
    }
}
#[cfg(windows)]
fn civil_seconds(tm:&Tm)->i64 {
    let year=tm.year as i64+1900;let y=year-1;
    let mut days=365*y+y.div_euclid(4)-y.div_euclid(100)+y.div_euclid(400);
    let leap=year%4==0&&(year%100!=0||year%400==0);
    for month in 0..tm.mon {days+=match month{1=>if leap{29}else{28},3|5|8|10=>30,_=>31};}
    days+=tm.mday as i64-1;
    (days-719162)*86400+tm.hour as i64*3600+tm.min as i64*60+tm.sec as i64
}
fn failed(heap:&Heap,errno:i32)->RuntimeError{
    let message=if cfg!(windows){"Invalid argument".into()}else{std::io::Error::from_raw_os_error(errno).to_string()};
    match heap.builtin_exception(BuiltinType::OSError,vec![Value::from(errno as i64),Value::from(message)],None).and_then(|e|heap.raise(e)){Ok(error)=>error,Err(error)=>error}
}
pub(super) fn call(heap:&Heap,name:&str,call:BoundCall)->RuntimeResult<Value>{
    if !call.varkw.is_empty(){return Err(RuntimeError::TypeError(format!("{name}() takes no keyword arguments")));}
    if call.varargs.len()>1{return Err(RuntimeError::TypeError(format!("{name}() takes at most 1 argument ({} given)",call.varargs.len())));}
    let _roots=call.varargs.iter().map(|v|heap.root(v.clone())).collect::<RuntimeResult<Vec<_>>>()?;
    let seconds=timestamp(heap,call.varargs.first())?;
    let _lock=CALENDAR.lock().map_err(|_|RuntimeError::RuntimeError("native calendar state is poisoned".into()))?;
    let mut tm=Tm::default();
    #[cfg(windows)] {
        let result=unsafe{if name=="gmtime"{_gmtime64_s(&mut tm,&seconds)}else{_localtime64_s(&mut tm,&seconds)}};
        if result!=0{return Err(failed(heap,result));}
    }
    #[cfg(unix)] {
        let result=unsafe{if name=="gmtime"{gmtime_r(&seconds,&mut tm)}else{localtime_r(&seconds,&mut tm)}};
        if result.is_null(){return Err(failed(heap,std::io::Error::last_os_error().raw_os_error().unwrap_or(22)));}
    }
    let values=vec![Value::from(tm.year as i64+1900),Value::from(tm.mon as i64+1),Value::from(tm.mday as i64),Value::from(tm.hour as i64),Value::from(tm.min as i64),Value::from(tm.sec as i64),Value::from((tm.wday+6)as i64%7),Value::from(tm.yday as i64+1),Value::from(tm.isdst as i64)];
    #[cfg(windows)] let (zone,offset)=if name=="gmtime"{(Value::from("UTC"),Value::from(0i64))}else{
        let mut out=[0u16;256];let format=[37u16,90,0];let len=unsafe{wcsftime(out.as_mut_ptr(),out.len(),format.as_ptr(),&tm)};
        if len==0{return Err(RuntimeError::Unsupported("native local timezone name is unavailable"));}
        let zone=String::from_utf16(&out[..len]).map_err(|_|RuntimeError::Unsupported("non-scalar local timezone name"))?;
        (Value::from(zone),Value::from(civil_seconds(&tm)-seconds))
    };
    #[cfg(unix)] let(zone,offset)={
        let zone=if tm.zone.is_null(){Value::None}else{Value::from(unsafe{std::ffi::CStr::from_ptr(tm.zone)}.to_str().map_err(|_|RuntimeError::Unsupported("non-UTF-8 native timezone name"))?)};
        (zone,Value::from(tm.offset as i64))
    };
    Ok(Value::Object(heap.allocate_time_struct(values,zone,offset)?))
}

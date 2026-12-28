use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use pyrustc_runtime::*;

fn table_hash<T: PyKey>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash_into(&mut hasher);
    hasher.finish()
}

#[test]
fn canonical_numeric_keys_preserve_lookup_across_nested_union_alternatives() {
    type Number = Union2<bool, Union2<i64, f64>>;
    let values = Dict::<Number, i64>::new();
    values.set(Union2::A(true), 7).unwrap();
    assert_eq!(values.get(&Union2::B(Union2::A(1))).unwrap(), 7);
    assert_eq!(values.get(&Union2::B(Union2::B(1.0))).unwrap(), 7);
    values.set(Union2::B(Union2::B(-0.0)), 9).unwrap();
    assert_eq!(values.get(&Union2::A(false)).unwrap(), 9);
    assert_eq!(values.get(&Union2::B(Union2::A(0))).unwrap(), 9);
    assert_eq!(values.len().unwrap(), 2);
    assert_eq!(table_hash(&1_i64), table_hash(&true));
    assert_eq!(table_hash(&1_i64), table_hash(&1.0_f64));
    assert_eq!(table_hash(&0_i64), table_hash(&-0.0_f64));

    let precise = Dict::<Union2<i64, f64>, i64>::new();
    precise.set(Union2::A(9_007_199_254_740_993), 1).unwrap();
    precise.set(Union2::B(9_007_199_254_740_992.0), 2).unwrap();
    assert_eq!(precise.len().unwrap(), 2);
    precise.set(Union2::A(i64::MIN), 3).unwrap();
    assert_eq!(precise.get(&Union2::B(i64::MIN as f64)).unwrap(), 3);
    precise.set(Union2::A(i64::MAX), 4).unwrap();
    assert!(
        precise
            .lookup(&Union2::B(9_223_372_036_854_775_808.0))
            .unwrap()
            .is_none()
    );
}

#[test]
fn tuple_hash_streams_preserve_nested_values_and_nan_aliases() {
    type Number = Union2<i64, f64>;
    let tuples = Dict::<(Number, (String, Number)), i64>::new();
    tuples
        .set((Union2::A(1), ("value".into(), Union2::B(-0.0))), 11)
        .unwrap();
    assert_eq!(
        tuples
            .get(&(Union2::B(1.0), ("value".into(), Union2::A(0))))
            .unwrap(),
        11
    );
    let variable = Dict::<PyTuple<Number>, i64>::new();
    variable
        .set(PyTuple::from_vec(vec![Union2::A(1), Union2::B(-0.0)]), 13)
        .unwrap();
    assert_eq!(
        variable
            .get(&PyTuple::from_vec(vec![Union2::B(1.0), Union2::A(0)]))
            .unwrap(),
        13
    );

    let first = fresh_float(f64::NAN).unwrap();
    let second = fresh_float(f64::NAN).unwrap();
    let nan_keys = Dict::<Number, i64>::new();
    nan_keys.set(Union2::B(first), 17).unwrap();
    assert_eq!(nan_keys.get(&Union2::B(first)).unwrap(), 17);
    assert!(nan_keys.lookup(&Union2::B(second)).unwrap().is_none());
    assert_eq!(
        nan_keys.set(Union2::B(f64::NAN), 19).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(
        table_hash(&EmptyTuple),
        table_hash(&PyTuple::<i64>::from_vec(vec![]))
    );
}

// Existing extensions only needed these two methods. They need not opt into
// hash_into to remain valid keys; mixed unions retain their legacy protocol.
#[derive(Clone)]
struct LegacyNumeric(i64);
impl PyKey for LegacyNumeric {
    fn key_eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
    fn key_hash(&self) -> u64 {
        self.0.key_hash()
    }
}
impl PyEq for LegacyNumeric {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self.0 == other.0)
    }
    fn numeric_value(&self) -> Option<NumericValue> {
        Some(NumericValue::Int(self.0))
    }
}

#[test]
fn preexisting_key_implementations_keep_the_fallback_and_numeric_union_contract() {
    let legacy = Dict::<LegacyNumeric, i64>::new();
    legacy.set(LegacyNumeric(3), 5).unwrap();
    assert_eq!(legacy.get(&LegacyNumeric(3)).unwrap(), 5);
    let numbers = Dict::<Union2<LegacyNumeric, i64>, i64>::new();
    numbers.set(Union2::A(LegacyNumeric(3)), 7).unwrap();
    assert_eq!(numbers.get(&Union2::B(3)).unwrap(), 7);
    numbers.set(Union2::B(3), 9).unwrap();
    assert_eq!(numbers.len().unwrap(), 1);
    assert_eq!(numbers.get(&Union2::A(LegacyNumeric(3))).unwrap(), 9);
    // The externally callable legacy hash values remain unchanged.
    assert_eq!(LegacyNumeric(3).key_hash(), 3_i64.key_hash());
}

#[derive(Clone)]
struct LegacyResidue(i64);
impl PyKey for LegacyResidue {
    fn key_eq(&self, other: &Self) -> bool {
        self.0 % 10 == other.0 % 10
    }
    fn key_hash(&self) -> u64 {
        (self.0 % 10).key_hash()
    }
}
impl PyEq for LegacyResidue {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self.0 == other.0)
    }
    fn numeric_value(&self) -> Option<NumericValue> {
        Some(NumericValue::Int(self.0))
    }
}

#[test]
fn a_legacy_key_union_does_not_replace_its_key_equality_with_numeric_equality() {
    // Cross-alternative numeric equality never applies to String. Within the
    // extension alternative its valid preexisting key_eq/hash must prevail.
    let values = Dict::<Union2<LegacyResidue, String>, i64>::new();
    values.set(Union2::A(LegacyResidue(1)), 11).unwrap();
    assert_eq!(values.get(&Union2::A(LegacyResidue(21))).unwrap(), 11);
    values.set(Union2::A(LegacyResidue(31)), 13).unwrap();
    assert_eq!(values.len().unwrap(), 1);
    assert_eq!(values.get(&Union2::A(LegacyResidue(1))).unwrap(), 13);
}

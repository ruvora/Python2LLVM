use pyrustc_runtime::{
    Bytes, Dict, ErrorKind, PyCompare, PyDisplay, PyEq, PyGraph, PyIdentity, PyIterable,
    PyTransfer, PyTruth, str_encode_utf8,
};
use std::{cmp::Ordering, process::Command};

fn python(source: &str) -> String {
    let output = Command::new("py")
        .args(["-3.14", "-c", source])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn immutable_shared_binary_storage_indexes_unsigned_octets() {
    let value = Bytes::from_vec(vec![0, 127, 128, 255]);
    let alias = value.clone();
    assert!(value.py_is(&alias).unwrap());
    assert_eq!(value.as_slice().as_ptr(), alias.as_slice().as_ptr());
    assert_eq!(value.len().unwrap(), 4);
    assert_eq!(value.get(0).unwrap(), 0);
    assert_eq!(value.get(-1).unwrap(), 255);
    assert_eq!(value.get(-2).unwrap(), 128);
    for index in [4, -5, i64::MIN, i64::MAX] {
        assert_eq!(value.get(index).unwrap_err().kind, ErrorKind::IndexError);
    }
    assert!(value.truthy().unwrap());
    assert!(!Bytes::default().truthy().unwrap());
    assert!(!Bytes::MAY_REACH);
    assert!(Bytes::ALWAYS_TRANSFERABLE);
    value.ensure_transferable().unwrap();
    assert_eq!(
        value
            .py_iter()
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap(),
        vec![0, 127, 128, 255]
    );
}

#[test]
fn byte_repr_matches_cpython_for_every_octet_and_quote_combination() {
    let values = [
        Bytes::from_vec((0..=255).collect()),
        Bytes::from_slice(b"'"),
        Bytes::from_slice(b"\""),
        Bytes::from_slice(b"'\"\\\n\r\t\0"),
        Bytes::default(),
    ];
    let actual = values
        .iter()
        .map(|value| value.py_repr().unwrap() + "\n")
        .collect::<String>();
    assert_eq!(
        actual,
        python(
            "for value in (bytes(range(256)), b\"'\", b'\"', b\"'\\\"\\\\\\n\\r\\t\\0\", b''):\n print(repr(value))"
        )
    );
}

#[test]
fn slicing_and_equality_are_binary_safe_and_keys_use_value_equality() {
    let value = Bytes::from_slice(&[0, 255, 128, 1]);
    assert_eq!(
        value.slice(None, None, Some(-1)).unwrap().as_slice(),
        &[1, 128, 255, 0]
    );
    assert_eq!(
        value.slice(Some(1), Some(4), Some(2)).unwrap().as_slice(),
        &[255, 1]
    );
    assert!(
        value
            .slice(None, None, None)
            .unwrap()
            .py_is(&value)
            .unwrap()
    );
    assert_eq!(
        value.slice(None, None, Some(0)).unwrap_err().kind,
        ErrorKind::ValueError
    );
    let other = Bytes::from_vec(vec![0, 255, 128, 1]);
    assert!(value.py_eq(&other).unwrap());
    assert!(!value.py_is(&other).unwrap());
    assert_eq!(
        value.py_cmp(&Bytes::from_slice(&[1])).unwrap(),
        Some(Ordering::Less)
    );
    let dict = Dict::from_pairs(vec![(value.clone(), 7_i64)]).unwrap();
    assert_eq!(dict.get(&other).unwrap(), 7);
    assert!(value.contains(&255).unwrap());
    assert_eq!(
        value.contains(&256).unwrap_err().kind,
        ErrorKind::ValueError
    );
}

#[test]
fn utf8_round_trip_preserves_multibyte_scalars_and_embedded_nul() {
    let text = "a\0한🙂é";
    let bytes = str_encode_utf8(text);
    assert_eq!(bytes.as_slice(), text.as_bytes());
    assert_eq!(bytes.decode_utf8().unwrap(), text);
    assert_eq!(Bytes::default().decode_utf8().unwrap(), "");
    let decoder = pyrustc_runtime::bytes_decode_callable(bytes.clone());
    let same_receiver = pyrustc_runtime::bytes_decode_callable(bytes);
    assert_eq!(decoder.call(()).unwrap(), text);
    assert!(decoder.py_eq(&same_receiver).unwrap());
    assert_eq!(decoder.thread_callable().unwrap().call(()).unwrap(), text);
    let encoder = pyrustc_runtime::str_encode_callable(text.to_owned());
    assert_eq!(encoder.call(()).unwrap().as_slice(), text.as_bytes());
}

#[test]
fn strict_utf8_errors_match_cpython_and_preserve_the_original_bytes() {
    let values: &[&[u8]] = &[
        &[0xff],
        &[0x80],
        &[0xc0, 0xaf],
        &[b'a', 0xe2, 0x82],
        &[0xf0, 0x9f, b'X'],
        &[0xed, 0xa0, 0x80],
        &[0xf4, 0x90, 0x80, 0x80],
    ];
    let actual = values
        .iter()
        .map(|value| {
            let bytes = Bytes::from_slice(value);
            let error = bytes.decode_utf8().unwrap_err();
            assert_eq!(error.kind, ErrorKind::UnicodeDecodeError);
            assert!(error.matches("UnicodeError") && error.matches("ValueError"));
            assert_eq!(error.argument_count(), 5);
            error.py_str().unwrap() + "\n"
        })
        .collect::<String>();
    assert_eq!(
        actual,
        python(
            "for value in (b'\\xff', b'\\x80', b'\\xc0\\xaf', b'a\\xe2\\x82', b'\\xf0\\x9fX', b'\\xed\\xa0\\x80', b'\\xf4\\x90\\x80\\x80'):\n try: value.decode()\n except UnicodeDecodeError as error: print(str(error))"
        )
    );
}

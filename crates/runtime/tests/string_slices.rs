use pyrustc_runtime::{ErrorKind, slice_positions, str_get, str_slice};

#[test]
fn unicode_slices_match_the_normalized_index_contract_without_a_character_buffer() {
    for text in ["", "a", "a한🙂éz", "αbC0123"] {
        let characters = text.chars().collect::<Vec<_>>();
        let bounds = [
            None,
            Some(i64::MIN),
            Some(-20),
            Some(-1),
            Some(0),
            Some(1),
            Some(3),
            Some(20),
            Some(i64::MAX),
        ];
        for start in bounds {
            for stop in bounds {
                for step in [
                    None,
                    Some(i64::MIN),
                    Some(-20),
                    Some(-2),
                    Some(-1),
                    Some(1),
                    Some(2),
                    Some(20),
                    Some(i64::MAX),
                ] {
                    let expected = slice_positions(characters.len(), start, stop, step)
                        .unwrap()
                        .into_iter()
                        .map(|index| characters[index])
                        .collect::<String>();
                    assert_eq!(
                        str_slice(text, start, stop, step).unwrap(),
                        expected,
                        "{text:?}[{start:?}:{stop:?}:{step:?}]"
                    );
                }
            }
        }
        assert_eq!(
            str_slice(text, None, None, Some(0)).unwrap_err().kind,
            ErrorKind::ValueError
        );
        for index in [i64::MIN, -20, -1, 0, 1, 3, 20, i64::MAX] {
            let normalized = if index < 0 {
                characters.len() as i128 + i128::from(index)
            } else {
                i128::from(index)
            };
            if normalized >= 0 && normalized < characters.len() as i128 {
                assert_eq!(
                    str_get(text, index).unwrap(),
                    characters[normalized as usize].to_string()
                );
            } else {
                assert_eq!(
                    str_get(text, index).unwrap_err().kind,
                    ErrorKind::IndexError
                );
            }
        }
    }
}

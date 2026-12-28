use pyrustc_runtime::{str_len, str_slice, str_slice_len_forward, str_strip, str_strip_lower};

#[test]
fn fused_strip_lower_keeps_the_existing_unicode_whitespace_and_case_rules() {
    for value in [
        "",
        "abc",
        "  ΑBÇ한🙂  ",
        "\u{1c}\u{1d}İΣ\u{1e}\u{1f}",
        "\u{2003}ΟΣ\u{3000}",
        "\tßẞİ\r\n",
        "a\u{301}한🙂",
    ] {
        assert_eq!(
            str_strip_lower(value),
            str_strip(value).to_lowercase(),
            "{value:?}"
        );
    }
}

#[test]
fn fused_positive_slice_lengths_match_allocated_slices_for_unicode_and_extreme_bounds() {
    for value in ["", "a", "αbÇ한🙂", "a\u{301}🙂yz"] {
        for start in [0, 1, 2, 5, 99, i64::MAX as u64] {
            for stop in [0, 1, 3, 5, 100, i64::MAX as u64] {
                let allocated =
                    str_slice(value, Some(start as i64), Some(stop as i64), Some(1)).unwrap();
                assert_eq!(
                    str_slice_len_forward(value, start, stop).unwrap(),
                    str_len(&allocated).unwrap(),
                    "{value:?}[{start}:{stop}]"
                );
            }
        }
        assert_eq!(str_slice_len_forward(value, u64::MAX, u64::MAX).unwrap(), 0);
        assert_eq!(
            str_slice_len_forward(value, 0, u64::MAX).unwrap(),
            str_len(value).unwrap()
        );
    }
}

"""Extract titlecase differences and case-ignorable ranges from pinned CPython."""

import argparse
from pathlib import Path
import sys
import unicodedata


assert sys.version_info[:3] == (3, 14, 8)
assert unicodedata.unidata_version == '16.0.0'


def case_ignorable(character):
    # A case-ignorable scalar lets sigma see the following A if one is present.
    return (f'AΣ{character}A'.lower()[1] == 'σ' and f'AΣ{character}'.lower()[1] == 'ς')


def rust_string(text):
    return ''.join('\\u{' + format(ord(character), 'x') + '}' for character in text)


def generate():
    ranges = []
    overrides = []
    lower_expansions = []
    for code in range(0x110000):
        character = chr(code)
        titled = character.title()
        if titled != character.upper():
            overrides.append(f'    (0x{code:x}, "{rust_string(titled)}"),\n')
        if len(character.lower()) > 1:
            lower_expansions.append(character)
        if case_ignorable(character):
            if ranges and ranges[-1][1] + 1 == code:
                ranges[-1][1] = code
            else:
                ranges.append([code, code])
    assert lower_expansions == ['\u0130']

    return '''// Generated from CPython 3.14.8 / UCD 16.0.0 by tests/generate_unicode_titlecase.py.
// Unicode data license: https://www.unicode.org/license.txt

pub(super) fn title_override(character: char) -> Option<&'static str> {
    TITLE_OVERRIDES
        .binary_search_by_key(&(character as u32), |entry| entry.0)
        .ok()
        .map(|index| TITLE_OVERRIDES[index].1)
}

pub(super) fn case_ignorable(character: char) -> bool {
    let code = character as u32;
    let index = CASE_IGNORABLE.partition_point(|&(_, end)| end < code);
    CASE_IGNORABLE.get(index).is_some_and(|&(start, _)| start <= code)
}

const TITLE_OVERRIDES: &[(u32, &str)] = &[
''' + ''.join(overrides) + '''];

const CASE_IGNORABLE: &[(u32, u32)] = &[
''' + ''.join(f'    (0x{first:x}, 0x{last:x}),\n' for first, last in ranges) + '];\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    destination = Path(__file__).resolve().parents[1] / 'src/strings/title_data.rs'
    content = generate()
    if args.check:
        assert destination.read_text(encoding='utf-8') == content, 'Unicode titlecase table differs'
    else:
        destination.write_text(content, encoding='utf-8', newline='\n')


if __name__ == '__main__':
    main()

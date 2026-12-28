//! Canonical ordering and composition over the pinned decomposition tables.
use super::data;

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

pub(super) fn combining_class(character: char) -> u8 {
    let code = u32::from(character);
    let index = data::COMBINING.partition_point(|&(_, end, _)| end < code);
    data::COMBINING.get(index)
        .filter(|&&(start, _, _)| start <= code)
        .map_or(0, |&(_, _, class)| class)
}

fn decomposition(table: &'static [(u32, &'static str)], code: u32) -> Option<&'static str> {
    table.binary_search_by_key(&code, |&(key, _)| key).ok().map(|index| table[index].1)
}

fn push_decomposed(output: &mut Vec<(char, u8)>, character: char, compatibility: bool) {
    let code = u32::from(character);
    if let Some(index) = code.checked_sub(S_BASE).filter(|index| *index < S_COUNT) {
        let leading = L_BASE + index / N_COUNT;
        let vowel = V_BASE + index % N_COUNT / T_COUNT;
        output.push((char::from_u32(leading).expect("Hangul leading consonant"), 0));
        output.push((char::from_u32(vowel).expect("Hangul vowel"), 0));
        let tail = index % T_COUNT;
        if tail != 0 {
            output.push((char::from_u32(T_BASE + tail).expect("Hangul trailing consonant"), 0));
        }
        return;
    }
    let mapping = if compatibility { decomposition(data::COMPATIBILITY, code) } else { None };
    if let Some(text) = mapping.or_else(|| decomposition(data::CANONICAL, code)) {
        output.extend(text.chars().map(|character| (character, combining_class(character))));
    } else {
        output.push((character, combining_class(character)));
    }
}

fn canonical_order(characters: &mut [(char, u8)]) {
    let mut start = 0;
    for index in 0..characters.len() {
        if characters[index].1 == 0 {
            characters[start..index].sort_by_key(|&(_, class)| class);
            start = index + 1;
        }
    }
    characters[start..].sort_by_key(|&(_, class)| class);
}

fn pair(first: char, second: char) -> Option<char> {
    let first = u32::from(first);
    let second = u32::from(second);
    if let Some(leading) = first.checked_sub(L_BASE).filter(|index| *index < L_COUNT)
        && let Some(vowel) = second.checked_sub(V_BASE).filter(|index| *index < V_COUNT)
    {
        return char::from_u32(S_BASE + leading * N_COUNT + vowel * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&first)
        && (first - S_BASE) % T_COUNT == 0
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&second)
    {
        return char::from_u32(first + second - T_BASE);
    }
    let key = (u64::from(first) << 21) | u64::from(second);
    let index = data::COMPOSITIONS.binary_search_by_key(&key, |&(key, _)| key).ok()?;
    char::from_u32(data::COMPOSITIONS[index].1)
}

fn canonical_compose(input: Vec<(char, u8)>) -> String {
    let mut output = Vec::with_capacity(input.len());
    let mut starter = None;
    let mut last_class = 0;
    for (character, class) in input {
        if let Some(index) = starter
            && (last_class == 0 || last_class < class)
            && let Some(combined) = pair(output[index], character)
        {
            output[index] = combined;
            continue;
        }
        if class == 0 {
            starter = Some(output.len());
        }
        output.push(character);
        last_class = class;
    }
    output.into_iter().collect()
}

pub(super) fn normalize(text: &str, compatibility: bool, compose: bool) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut ordered = Vec::new();
    for character in text.chars() {
        push_decomposed(&mut ordered, character, compatibility);
    }
    canonical_order(&mut ordered);
    if compose {
        canonical_compose(ordered)
    } else {
        ordered.into_iter().map(|(character, _)| character).collect()
    }
}

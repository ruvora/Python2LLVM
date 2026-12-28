//! Canonical descriptors over the existing finite native substring methods.
//! Documents are CPython 3.14.8 Unicode method data (PSF license).
use super::*;
native_descriptor_method!(descriptor_startswith, "startswith");
native_descriptor_method!(descriptor_endswith, "endswith");
native_descriptor_method!(descriptor_find, "find");
native_descriptor_method!(descriptor_rfind, "rfind");
native_descriptor_method!(descriptor_index, "index");
native_descriptor_method!(descriptor_rindex, "rindex");
native_descriptor_method!(descriptor_count, "count");
native_descriptor_method!(descriptor_replace, "replace");
native_descriptor_method!(descriptor_partition, "partition");
native_descriptor_method!(descriptor_rpartition, "rpartition");
native_descriptor_method!(descriptor_strip, "strip");
native_descriptor_method!(descriptor_lstrip, "lstrip");
native_descriptor_method!(descriptor_rstrip, "rstrip");
native_descriptor_method!(descriptor_split, "split");
native_descriptor_method!(descriptor_rsplit, "rsplit");
pub(in crate::strings) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    for (name, code, doc) in [
        (
            "startswith",
            descriptor_startswith as crate::NativeCode,
            "Return True if the string starts with the specified prefix, False otherwise.\n\n  prefix\n    A string or a tuple of strings to try.\n  start\n    Optional start position. Default: start of the string.\n  end\n    Optional stop position. Default: end of the string.",
        ),
        (
            "endswith",
            descriptor_endswith as crate::NativeCode,
            "Return True if the string ends with the specified suffix, False otherwise.\n\n  suffix\n    A string or a tuple of strings to try.\n  start\n    Optional start position. Default: start of the string.\n  end\n    Optional stop position. Default: end of the string.",
        ),
        (
            "find",
            descriptor_find as crate::NativeCode,
            "Return the lowest index in S where substring sub is found, such that sub is contained within S[start:end].\n\nOptional arguments start and end are interpreted as in slice\nnotation.  Return -1 on failure.",
        ),
        (
            "rfind",
            descriptor_rfind as crate::NativeCode,
            "Return the highest index in S where substring sub is found, such that sub is contained within S[start:end].\n\nOptional arguments start and end are interpreted as in slice\nnotation.  Return -1 on failure.",
        ),
        (
            "index",
            descriptor_index as crate::NativeCode,
            "Return the lowest index in S where substring sub is found, such that sub is contained within S[start:end].\n\nOptional arguments start and end are interpreted as in slice\nnotation.  Raises ValueError when the substring is not found.",
        ),
        (
            "rindex",
            descriptor_rindex as crate::NativeCode,
            "Return the highest index in S where substring sub is found, such that sub is contained within S[start:end].\n\nOptional arguments start and end are interpreted as in slice\nnotation.  Raises ValueError when the substring is not found.",
        ),
        (
            "count",
            descriptor_count as crate::NativeCode,
            "Return the number of non-overlapping occurrences of substring sub in string S[start:end].\n\nOptional arguments start and end are interpreted as in slice\nnotation.",
        ),
        (
            "replace",
            descriptor_replace as crate::NativeCode,
            "Return a copy with all occurrences of substring old replaced by new.\n\n  count\n    Maximum number of occurrences to replace.\n    -1 (the default value) means replace all occurrences.\n\nIf the optional argument count is given, only the first count occurrences are\nreplaced.",
        ),
        (
            "partition",
            descriptor_partition as crate::NativeCode,
            "Partition the string into three parts using the given separator.\n\nThis will search for the separator in the string.  If the separator\nis found, returns a 3-tuple containing the part before the\nseparator, the separator itself, and the part after it.\n\nIf the separator is not found, returns a 3-tuple containing\nthe original string and two empty strings.",
        ),
        (
            "rpartition",
            descriptor_rpartition as crate::NativeCode,
            "Partition the string into three parts using the given separator.\n\nThis will search for the separator in the string, starting at the\nend.  If the separator is found, returns a 3-tuple containing the\npart before the separator, the separator itself, and the part after\nit.\n\nIf the separator is not found, returns a 3-tuple containing two\nempty strings and the original string.",
        ),
        (
            "strip",
            descriptor_strip as crate::NativeCode,
            "Return a copy of the string with leading and trailing whitespace removed.\n\nIf chars is given and not None, remove characters in chars instead.",
        ),
        (
            "lstrip",
            descriptor_lstrip as crate::NativeCode,
            "Return a copy of the string with leading whitespace removed.\n\nIf chars is given and not None, remove characters in chars instead.",
        ),
        (
            "rstrip",
            descriptor_rstrip as crate::NativeCode,
            "Return a copy of the string with trailing whitespace removed.\n\nIf chars is given and not None, remove characters in chars instead.",
        ),
        (
            "split",
            descriptor_split as crate::NativeCode,
            "Return a list of the substrings in the string, using sep as the separator string.\n\n  sep\n    The separator used to split the string.\n\n    When set to None (the default value), will split on any\n    whitespace character (including \\n \\r \\t \\f and spaces) and\n    will discard empty strings from the result.\n  maxsplit\n    Maximum number of splits.\n    -1 (the default value) means no limit.\n\nSplitting starts at the front of the string and works to the end.\n\nNote, str.split() is mainly useful for data that has been\nintentionally delimited.  With natural text that includes\npunctuation, consider using the regular expression module.",
        ),
        (
            "rsplit",
            descriptor_rsplit as crate::NativeCode,
            "Return a list of the substrings in the string, using sep as the separator string.\n\n  sep\n    The separator used to split the string.\n\n    When set to None (the default value), will split on any\n    whitespace character (including \\n \\r \\t \\f and spaces) and\n    will discard empty strings from the result.\n  maxsplit\n    Maximum number of splits.\n    -1 (the default value) means no limit.\n\nSplitting starts at the end of the string and works to the front.",
        ),
    ] {
        let descriptor = heap.method_descriptor(class, name, Some(doc), code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(())
}

# Native notice supplements

Some locked release archives omit their license file. `write_web_notices`
verifies the package version, SPDX declaration, registry VCS revision and the
supplement's SHA256 before packaging these files. It also copies the original
registry `Cargo.toml.orig` declaration. The build does not fetch these texts.

| Packages | Included text | Provenance |
|---|---|---|
| rustpython-format/rustpython-literal 0.4.0 | RustPython-Parser-0.4.0-LICENSE | Exact [MIT notice at the registry VCS revision](https://github.com/RustPython/Parser/blob/8dd2aea26778d8d6917770f8e32bea1b9cdc0ae8/LICENSE) |
| hexf-parse 0.2.1 | CC0-1.0.txt | [Canonical CC0 1.0 legal text](https://creativecommons.org/publicdomain/zero/1.0/legalcode.txt), alongside its original CC0-1.0 Cargo declaration at revision 4225763d744183d720f575ae96d04161b4d08ea0 |
| unic-char-property/range/common/ucd-version 0.9.0 | Original MIT, Apache, COPYRIGHT and AUTHORS | Exact upstream revision 5878605364af97a3358368a6eaef02104af2e016 |
| unic-ucd-category 0.9.0 | Original MIT, Apache, COPYRIGHT and AUTHORS | Exact upstream revision 8a6ce83063d90b91ae2ce59eddb803edd393fca9 |

The CC0 text is explicitly identified as canonical license text, rather than a
license file contained in the hexf-parse archive. The manifest records this
distinction, source URL, upstream revision, output byte count and SHA256.

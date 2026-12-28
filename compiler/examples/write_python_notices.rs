//! Copy original Python/PSF license bytes from a verified frozen input ledger.
//! Builder-only, no Python/PowerShell, source execution, or link-map inference.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let result: Result<(), String> = (|| {
        let mut args = env::args_os().skip(1);
        let inventory = PathBuf::from(
            args.next()
                .ok_or("usage: write_python_notices INVENTORY DESTINATION")?,
        );
        let destination = PathBuf::from(
            args.next()
                .ok_or("usage: write_python_notices INVENTORY DESTINATION")?,
        );
        if args.next().is_some() {
            return Err("unexpected argument".into());
        }
        let count = write_notices(&inventory, &destination)?;
        println!(
            "Copied {count} verified original Python/PSF license files; original framework execution is a separate gate."
        );
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("cannot package Python notices: {error}");
        std::process::exit(1);
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string {name}"))
}
fn array<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing array {name}"))
}
fn digest(value: &Value, name: &str) -> Result<String, String> {
    let value = field(value, name)?;
    if value.len() != 64 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("invalid SHA256 for {name}"));
    }
    Ok(value.to_ascii_lowercase())
}
fn relative(value: &str) -> Result<PathBuf, String> {
    if value.is_empty()
        || value.contains(['\\', ':', '\0'])
        || value.starts_with('/')
        || value
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(format!(
            "license input must be a portable relative path without traversal: {value:?}"
        ));
    }
    Ok(value.split('/').collect())
}
fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}
fn canonical(path: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_notices(inventory: &Path, destination: &Path) -> Result<usize, String> {
    let inventory = canonical(inventory)?;
    let base = inventory.parent().ok_or("inventory has no parent")?;
    let inventory_bytes = read(&inventory)?;
    let original: Value = serde_json::from_slice(&inventory_bytes).map_err(|e| e.to_string())?;
    let ledger_bytes = read(&base.join("package-inputs.json"))?;
    let ledger: Value = serde_json::from_slice(&ledger_bytes).map_err(|e| e.to_string())?;
    let inventory_sha = sha256(&inventory_bytes);
    if original["schema_version"] != 1
        || ledger["InventoryBytesPreserved"] != true
        || digest(&ledger, "OriginalInventorySha256")? != inventory_sha
        || digest(&ledger, "SourceTreeSha256")? != digest(&original, "source_tree_sha256")?
    {
        return Err("frozen inventory/ledger SHA256 mismatch".into());
    }
    let inventory_key = relative(field(&ledger, "Inventory")?)?;
    let prefix = inventory_key
        .parent()
        .ok_or("ledger inventory has no parent")?;
    let mut copied = BTreeMap::new();
    for record in array(&ledger, "FilesCopied")? {
        let key = relative(field(record, "Path")?)?;
        if copied.insert(key, record).is_some() {
            return Err("duplicate frozen input ledger path".into());
        }
    }
    let inventory_record = copied
        .get(&inventory_key)
        .ok_or("inventory is absent from frozen input ledger")?;
    if digest(inventory_record, "Sha256")? != inventory_sha
        || inventory_record["Bytes"].as_u64() != Some(inventory_bytes.len() as u64)
    {
        return Err("inventory ledger record differs".into());
    }
    let mut planned = Vec::new();
    for package in array(&original, "packages")? {
        let name = field(package, "name")?;
        let version = field(package, "version")?;
        for license in package
            .get("provenance")
            .and_then(|p| p.get("license_files"))
            .and_then(Value::as_array)
            .ok_or_else(|| format!("package {name} lacks license provenance"))?
        {
            let spelling = field(license, "path")?;
            let path = relative(spelling)?;
            let source = base.join(&path);
            let resolved = canonical(&source)?;
            if !resolved.starts_with(base) || !resolved.is_file() {
                return Err(format!("license escapes frozen package inputs: {spelling}"));
            }
            let expected = digest(license, "sha256")?;
            let record = copied
                .get(&prefix.join(&path))
                .ok_or_else(|| format!("license absent from frozen input ledger: {spelling}"))?;
            let body = read(&resolved)?;
            if sha256(&body) != expected
                || digest(record, "Sha256")? != expected
                || record["Bytes"].as_u64() != Some(body.len() as u64)
            {
                return Err(format!("license SHA256/size mismatch: {spelling}"));
            }
            planned.push((
                name.to_owned(),
                version.to_owned(),
                spelling.to_owned(),
                source,
                resolved,
                expected,
                body,
            ));
        }
    }
    if planned.is_empty() {
        return Err("inventory contains no original package licenses".into());
    }
    if destination.exists()
        && fs::read_dir(destination)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("Python notice destination must be empty".into());
    }
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    let mut notices = Vec::new();
    let mut checksums = String::new();
    for (index, (name, version, spelling, source, resolved, expected, body)) in
        planned.into_iter().enumerate()
    {
        let file = format!("{index:03}-{}.txt", &expected[..16]);
        let output = destination.join(&file);
        fs::write(&output, &body).map_err(|e| e.to_string())?;
        if read(&output)? != body || canonical(&source)? != resolved || read(&source)? != body {
            return Err(format!("license changed while packaging: {spelling}"));
        }
        checksums.push_str(&format!("{expected}  {file}\n"));
        notices.push(json!({"Package":name,"Version":version,"OriginalPath":spelling,"Path":file,"Sha256":expected,"Bytes":body.len()}));
    }
    let manifest = json!({"Scope":"Original license texts for all packages in the explicit frozen Python source inventory, including CPython PSF. Conservative input inventory; not an optimized link map or proof of framework execution.","OriginalInventorySha256":inventory_sha,"PackageInputsSha256":sha256(&ledger_bytes),"Files":notices,"OriginalFrameworksExecuted":false});
    let mut bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    fs::write(destination.join("manifest.json"), &bytes).map_err(|e| e.to_string())?;
    checksums.push_str(&format!("{}  manifest.json\n", sha256(&bytes)));
    fs::write(destination.join("SHA256SUMS"), checksums).map_err(|e| e.to_string())?;
    Ok(manifest["Files"].as_array().unwrap().len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = env::temp_dir().join(format!(
                "pyrustc-python-notices-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            assert!(!root.exists());
            fs::create_dir_all(&root).unwrap();
            Self(canonical(&root).unwrap())
        }
        fn input(&self) -> PathBuf {
            let license = self.0.join("source/licenses/PSF.txt");
            fs::create_dir_all(license.parent().unwrap()).unwrap();
            let text = b"Original PSF notice\r\n\x00preserved bytes\r\n";
            fs::write(&license, text).unwrap();
            let source = self.0.join("source/inventory.json");
            let input = json!({"schema_version":1,"source_tree_sha256":sha256(b"source rows"),"packages":[{"name":"cpython-stdlib","version":"3.14.8","provenance":{"license_files":[{"path":"licenses/PSF.txt","sha256":sha256(text)}]}}]});
            let bytes = serde_json::to_vec(&input).unwrap();
            fs::write(&source, &bytes).unwrap();
            let ledger = json!({"Inventory":"build-inputs/package-sources/inventory.json","InventoryBytesPreserved":true,"OriginalInventorySha256":sha256(&bytes),"SourceTreeSha256":sha256(b"source rows"),"FilesCopied":[{"Path":"build-inputs/package-sources/inventory.json","Sha256":sha256(&bytes),"Bytes":bytes.len()},{"Path":"build-inputs/package-sources/licenses/PSF.txt","Sha256":sha256(text),"Bytes":text.len()}]});
            fs::write(
                self.0.join("source/package-inputs.json"),
                serde_json::to_vec(&ledger).unwrap(),
            )
            .unwrap();
            source
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let actual = canonical(&self.0).unwrap();
            assert!(actual.starts_with(canonical(&env::temp_dir()).unwrap()));
            assert!(
                actual
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("pyrustc-python-notices-")
            );
            fs::remove_dir_all(actual).unwrap();
        }
    }
    #[test]
    fn copied_psf_original_bytes_and_manifest_hashes_are_exact() {
        let f = Fixture::new();
        let input = f.input();
        let out = f.0.join("out");
        assert_eq!(write_notices(&input, &out).unwrap(), 1);
        let data: Value =
            serde_json::from_slice(&read(&out.join("manifest.json")).unwrap()).unwrap();
        let path = field(&data["Files"][0], "Path").unwrap();
        assert_eq!(
            read(&out.join(path)).unwrap(),
            read(&f.0.join("source/licenses/PSF.txt")).unwrap()
        );
        assert_eq!(
            sha256(&read(&out.join(path)).unwrap()),
            field(&data["Files"][0], "Sha256").unwrap()
        );
        assert!(
            read(&out.join("SHA256SUMS"))
                .unwrap()
                .ends_with(b"  manifest.json\n")
        );
        assert!(write_notices(&input, &out).unwrap_err().contains("empty"));
    }
    #[test]
    fn tampered_license_and_frozen_ledger_are_rejected_before_output() {
        let f = Fixture::new();
        let input = f.input();
        fs::write(f.0.join("source/licenses/PSF.txt"), b"changed").unwrap();
        assert!(
            write_notices(&input, &f.0.join("out"))
                .unwrap_err()
                .contains("mismatch")
        );
        assert!(!f.0.join("out").exists());
        let input = f.input();
        let path = f.0.join("source/package-inputs.json");
        let mut ledger: Value = serde_json::from_slice(&read(&path).unwrap()).unwrap();
        ledger["OriginalInventorySha256"] = json!(sha256(b"changed"));
        fs::write(path, serde_json::to_vec(&ledger).unwrap()).unwrap();
        assert!(
            write_notices(&input, &f.0.join("out"))
                .unwrap_err()
                .contains("mismatch")
        );
    }
    #[test]
    fn portable_license_paths_reject_traversal_drives_and_backslashes() {
        for path in [
            "../PSF.txt",
            "/PSF.txt",
            "C:/PSF.txt",
            "C:PSF.txt",
            "a\\PSF.txt",
            "a//PSF.txt",
            "a/./PSF.txt",
        ] {
            assert!(relative(path).is_err(), "{path}");
        }
        assert_eq!(
            relative("licenses/PSF.txt").unwrap(),
            Path::new("licenses/PSF.txt")
        );
    }
    #[test]
    fn sha256_standard_vectors() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
fn sha256(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&(bytes.len() as u64).wrapping_mul(8).to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut words = [0_u32; 64];
        for (index, chunk) in block.chunks_exact(4).enumerate() {
            words[index] = u32::from_be_bytes(chunk.try_into().expect("four bytes"));
        }
        for index in 16..64 {
            let a = words[index - 15];
            let b = words[index - 2];
            words[index] = words[index - 16]
                .wrapping_add(a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3))
                .wrapping_add(words[index - 7])
                .wrapping_add(b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10));
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let first = h
                .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let second = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
                .wrapping_add((a & b) ^ (a & c) ^ (b & c));
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
        }
        for (word, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = word.wrapping_add(value);
        }
    }
    state
        .into_iter()
        .map(|word| format!("{word:08x}"))
        .collect()
}

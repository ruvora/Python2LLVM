//! Package original notices for a conservative native SDK dependency graph.
//! This tool has no Python/PowerShell dependency and does not inspect link maps.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const ROOTS: [&str; 5] = [
    "pyrustc-runtime",
    "pyrustc-web-runtime",
    "pyrustc-web-db",
    "pyrustc-web-compat-runtime",
    "pyrustc-web-compat-server",
];
const SCOPE: &str = "Conservative host-filtered Cargo SDK dependency graph rooted at the five native runtime and server crates. Registry notices are supplemented by hash-verified upstream revision notices or explicitly identified canonical license text when a release archive omits it. Normal and build dependencies are included; dev-only edges are excluded. Cargo workspace feature unification can add dependencies. This is not the list of objects or packages remaining after optimization and linking.";

fn main() {
    if let Err(error) = run() {
        eprintln!("cannot package native notices: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut arguments = env::args_os().skip(1);
    let destination = PathBuf::from(arguments.next().ok_or(
        "usage: write_web_notices DESTINATION [--toolchain PINNED_TOOLCHAIN] [--ca-copyright PATH]",
    )?);
    let mut toolchain = if cfg!(windows) {
        "nightly-2026-12-03-x86_64-pc-windows-gnu".to_owned()
    } else {
        "nightly-2026-12-03".to_owned()
    };
    let mut ca_copyright = PathBuf::from("/usr/share/doc/ca-certificates/copyright");
    while let Some(option) = arguments.next() {
        match option.to_str() {
            Some("--toolchain") => {
                toolchain = arguments
                    .next()
                    .ok_or("missing toolchain")?
                    .into_string()
                    .map_err(|_| "toolchain is not UTF-8")?;
            }
            Some("--ca-copyright") => {
                ca_copyright = PathBuf::from(arguments.next().ok_or("missing CA copyright path")?);
            }
            _ => return Err(format!("unknown option {}", option.to_string_lossy())),
        }
    }
    if toolchain != "nightly-2026-12-03" && !toolchain.starts_with("nightly-2026-12-03-") {
        return Err("notices require the pinned nightly-2026-12-03 toolchain".into());
    }
    fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
    if fs::read_dir(&destination)
        .map_err(|error| error.to_string())?
        .next()
        .is_some()
    {
        return Err("destination must be empty, so stale notices cannot enter an image".into());
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2)
        .ok_or("compiler has no workspace parent")?;
    // rustup run selects exactly the same pinned Cargo as `cargo +TOOLCHAIN`,
    // including when PATH first contains a real toolchain binary, not a proxy.
    let rustc_version = output(pinned(&toolchain, "rustc").arg("-vV"))?;
    let host = rustc_version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("rustc did not report its host")?
        .to_owned();
    let metadata: Value = serde_json::from_str(&output(
        pinned(&toolchain, "cargo").current_dir(workspace).args([
            "metadata",
            "--locked",
            "--filter-platform",
            &host,
            "--format-version",
            "1",
        ]),
    )?)
    .map_err(|error| error.to_string())?;
    let selected = native_graph(&metadata)?;
    let packages = array(&metadata, "packages")?
        .iter()
        .map(|package| Ok((string(package, "id")?.to_owned(), package)))
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    let mut notices = Vec::new();
    for id in selected {
        let package = packages
            .get(&id)
            .ok_or("dependency package is absent from metadata")?;
        let name = string(package, "name")?;
        let version = string(package, "version")?;
        let source = package.get("source").filter(|value| !value.is_null());
        let mut texts = Vec::new();
        if source.is_some() {
            let manifest = Path::new(string(package, "manifest_path")?);
            let package_root = manifest.parent().ok_or("package manifest has no parent")?;
            let directory = PathBuf::from("packages")
                .join(format!("{name}-{version}-{}", &sha256(id.as_bytes())[..12]));
            let mut files = BTreeSet::new();
            collect_notice_files(package_root, package_root, false, &mut files)?;
            if let Some(license_file) = package.get("license_file").and_then(Value::as_str) {
                let license_file = package_root.join(license_file);
                let canonical_root =
                    fs::canonicalize(package_root).map_err(|error| error.to_string())?;
                let canonical =
                    fs::canonicalize(&license_file).map_err(|error| error.to_string())?;
                if !canonical.starts_with(&canonical_root) {
                    return Err(format!("license file escapes package {name}"));
                }
                files.insert(license_file);
            }
            if files.is_empty() {
                texts.extend(
                    supplement_notices(workspace, package, package_root, &destination, &directory)?
                        .ok_or_else(|| {
                            format!("original license text is missing for {name} {version}")
                        })?,
                );
            }
            for file in files {
                let relative = file
                    .strip_prefix(package_root)
                    .map_err(|error| error.to_string())?;
                texts.push(copy_notice(
                    &file,
                    &destination,
                    &directory.join(relative),
                    &relative.to_string_lossy().replace('\\', "/"),
                )?);
            }
            if name == "libsqlite3-sys" {
                let source_path = package_root.join("sqlite3/sqlite3.c");
                let bytes = fs::read(&source_path).map_err(|error| error.to_string())?;
                let (start, end) = sqlite_notice(&bytes)?;
                let relative = directory.join("SQLite-PUBLIC-DOMAIN.txt");
                let mut notice = write_notice(
                    &destination,
                    &relative,
                    &bytes[start..end],
                    "sqlite3/sqlite3.c (verbatim copyright comment)",
                )?;
                notice["source_sha256"] = json!(sha256(&bytes));
                notice["source_byte_range"] = json!([start, end]);
                texts.push(notice);
            }
        }
        if name == "pyrustc-web-compat-core" {
            let relative = Path::new("third-party/pydantic-port/UPSTREAM-LICENSE");
            let bytes = fs::read(workspace.join(relative)).map_err(|error| error.to_string())?;
            if sha256(&bytes) != "2afdd30d54b4d62b6f488a6bcc1546e84ec5061f13f4209c03d012348783795a" {
                return Err("pydantic-core 2.50.5 upstream MIT notice hash mismatch".into());
            }
            let mut notice = write_notice(
                &destination,
                Path::new("adapted/pydantic-core-2.50.5/LICENSE"),
                &bytes,
                "pydantic-core 2.50.5 source archive LICENSE (adapted CoreSchema and native runtime code)",
            )?;
            notice["notice_kind"] = json!("adapted-source-upstream-license");
            notice["upstream_version"] = json!("2.50.5");
            texts.push(notice);
        }
        notices.push(json!({
            "name": name, "version": version, "id": id,
            "source": package["source"], "license": package["license"],
            "license_file": package["license_file"], "notices": texts,
            "local_package_note": if source.is_none() { Some("Local workspace metadata. Any listed notices cover identified upstream inputs.") } else { None },
        }));
    }
    let sysroot = output(pinned(&toolchain, "rustc").args(["--print", "sysroot"]))?;
    let rust_copyright = Path::new(sysroot.trim()).join("share/doc/rust/COPYRIGHT-library.html");
    let rust_notice = copy_notice(
        &rust_copyright,
        &destination,
        Path::new("Rust-COPYRIGHT-library.html"),
        "pinned Rust distribution share/doc/rust/COPYRIGHT-library.html",
    )?;
    let ca_notice = if ca_copyright.is_file() {
        Some(copy_notice(
            &ca_copyright,
            &destination,
            Path::new("ca-certificates-copyright"),
            "/usr/share/doc/ca-certificates/copyright from the Debian builder whose certificate bundle is copied into the image",
        )?)
    } else if cfg!(target_os = "linux") {
        return Err("builder CA certificate package copyright is missing".into());
    } else {
        None
    };
    let manifest = json!({
        "schema_version": 1, "scope": SCOPE, "is_post_link_inventory": false,
        "root_packages": ROOTS, "target_host": host, "toolchain": toolchain,
        "rustc_version": rustc_version,
        "cargo_lock_sha256": sha256(&fs::read(workspace.join("Cargo.lock")).map_err(|error| error.to_string())?),
        "packages": notices, "rust_distribution_notice": rust_notice,
        "ca_certificates_notice": ca_notice,
        "generated_data": generated_data_notices(workspace,&destination)?,
    });
    let mut index = format!(
        "# Native SDK third-party notices\n\n{SCOPE}\n\nTarget host: `{host}`. Resolved from the pinned Cargo.lock. Original notice bytes are copied without newline or encoding changes. SHA256 values and package sources are recorded in [manifest.json](manifest.json).\n\n"
    );
    for package in manifest["packages"]
        .as_array()
        .ok_or("notice package list missing")?
    {
        index.push_str(&format!(
            "## {} {}\n\nLicense expression: `{}`. Source: `{}`.\n\n",
            package["name"].as_str().unwrap(),
            package["version"].as_str().unwrap(),
            package["license"].as_str().unwrap_or("not specified"),
            package["source"].as_str().unwrap_or("local workspace")
        ));
        for text in package["notices"].as_array().unwrap() {
            let path = text["path"].as_str().unwrap();
            index.push_str(&format!(
                "- [{}]({}) — SHA256 `{}`\n",
                path,
                path.replace(' ', "%20"),
                text["sha256"].as_str().unwrap()
            ));
        }
        index.push('\n');
    }
    for data in manifest["generated_data"]
        .as_array()
        .ok_or("generated data notices missing")?
    {
        index.push_str(&format!("## {}\n\nSource data and generation provenance are recorded separately from the Cargo dependency graph.\n\n",data["name"].as_str().unwrap()));
        for notice in data["notices"].as_array().unwrap() {
            let path = notice["path"].as_str().unwrap();
            index.push_str(&format!(
                "- [{path}]({path}) — SHA256 `{}`\n",
                notice["sha256"].as_str().unwrap()
            ));
        }
        index.push('\n');
    }
    index.push_str("## Rust and certificate bundle\n\n- [Unmodified pinned Rust standard library copyright document](Rust-COPYRIGHT-library.html)\n");
    if ca_notice.is_some() {
        index.push_str("- [Builder CA certificate package copyright](ca-certificates-copyright)\n");
    }
    fs::write(destination.join("NOTICES.md"), index).map_err(|error| error.to_string())?;
    fs::write(
        destination.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    println!(
        "Packaged notices for {} Cargo packages ({host}) in {}",
        notices.len(),
        destination.display()
    );
    Ok(())
}

fn verified_unicode_decimal(workspace: &Path, metadata: &Value) -> Result<(), String> {
    if metadata["SchemaVersion"] != 1
        || metadata["UnicodeVersion"] != "16.0.0"
        || metadata["License"] != "Unicode-3.0"
        || metadata["Output"] != "web-compat-runtime/src/strings/decimal.rs"
        || metadata["LicenseFile"] != "compat/web/licenses/Unicode-3.0.txt"
        || metadata["LicenseSha256"]
            != "e7a93b009565cfce55919a381437ac4db883e9da2126fa28b91d12732bc53d96"
    {
        return Err(
            "Unicode decimal data provenance does not match the pinned data/license contract"
                .into(),
        );
    }
    for (path, key) in [
        ("crates/web-compat-runtime/src/strings/decimal.rs", "OutputSha256"),
        ("tools/build-support/v180-r1/host-source/scripts/generate-unicode-decimal.py", "GeneratorSha256"),
        ("third-party/unicode/Unicode-3.0.txt", "LicenseSha256"),
    ] {
        let bytes = fs::read(workspace.join(path)).map_err(|error| error.to_string())?;
        if metadata[key].as_str() != Some(sha256(&bytes).as_str()) {
            return Err(format!("Unicode generated data SHA256 mismatch: {path}"));
        }
    }
    Ok(())
}
fn generated_data_notices(workspace: &Path, destination: &Path) -> Result<Vec<Value>, String> {
    let metadata_path = workspace.join("third-party/unicode/unicode-decimal.json");
    let metadata: Value =
        serde_json::from_slice(&fs::read(&metadata_path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    verified_unicode_decimal(workspace, &metadata)?;
    let directory = Path::new("generated-data/unicode-decimal");
    let license = copy_notice(
        &workspace.join("third-party/unicode/Unicode-3.0.txt"),
        destination,
        &directory.join("Unicode-3.0.txt"),
        "Unicode License V3 original bytes",
    )?;
    let provenance = copy_notice(
        &metadata_path,
        destination,
        &directory.join("provenance.json"),
        "Checked-in CPython/Unicode generation provenance",
    )?;
    let mut notices = vec![
        json!({"name":"Unicode 16.0.0 decimal digit data","license":"Unicode-3.0","provenance":metadata,"notices":[license,provenance]}),
    ];
    let metadata_path = workspace.join("third-party/unicode/unicode-identifiers.json");
    let metadata: Value =
        serde_json::from_slice(&fs::read(&metadata_path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    verified_unicode_identifiers(workspace, &metadata)?;
    let directory = Path::new("generated-data/unicode-identifiers");
    let license = copy_notice(
        &workspace.join("third-party/unicode/Unicode-3.0.txt"),
        destination,
        &directory.join("Unicode-3.0.txt"),
        "Unicode License V3 original bytes",
    )?;
    let provenance = copy_notice(
        &metadata_path,
        destination,
        &directory.join("provenance.json"),
        "Checked-in CPython/Unicode identifier generation provenance",
    )?;
    notices.push(json!({"name":"Unicode 16.0.0 identifier data","license":"Unicode-3.0","provenance":metadata,"notices":[license,provenance]}));
    let metadata_path = workspace.join("crates/web-compat-runtime/SRE_UNICODE_REFERENCE.json");
    let metadata: Value =
        serde_json::from_slice(&fs::read(&metadata_path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    verified_sre_unicode(workspace, &metadata)?;
    let directory = Path::new("generated-data/sre-unicode");
    let license = copy_notice(
        &workspace.join("third-party/unicode/Unicode-3.0.txt"),
        destination,
        &directory.join("Unicode-3.0.txt"),
        "Unicode License V3 original bytes",
    )?;
    let provenance = copy_notice(
        &metadata_path,
        destination,
        &directory.join("provenance.json"),
        "Checked-in pinned CPython extraction and upstream Unicode provenance",
    )?;
    notices.push(json!({"name":"Unicode 16.0.0 SRE property and case-map data","license":"Unicode-3.0","provenance":metadata,"notices":[license,provenance]}));
    let metadata_path = workspace.join("crates/compiler/src/compat_stdlib/TYPES_REFERENCE.json");
    let metadata: Value = serde_json::from_slice(&fs::read(&metadata_path).map_err(|error|error.to_string())?).map_err(|error|error.to_string())?;
    verified_types_supplement(workspace,&metadata)?;
    let directory=Path::new("generated-data/cpython-types-supplement");
    let mut texts=Vec::new();
    for (source,target) in [
        ("crates/compiler/src/compat_stdlib/LICENSE.txt","LICENSE.txt"),
        ("crates/compiler/src/compat_stdlib/types_3_14_8.py","types_3_14_8.py"),
        ("crates/compiler/src/compat_stdlib/generate_reference.py","generate_reference.py"),
        ("crates/web-compat-runtime/src/builtin_docs.rs","builtin_docs.rs"),
        ("crates/compiler/src/compat_stdlib/TYPES_REFERENCE.json","provenance.json"),
    ] { texts.push(copy_notice(&workspace.join(source),destination,&directory.join(target),source)?); }
    notices.push(json!({"name":"CPython 3.14.8 original DynamicClassAttribute AOT source and canonical builtin documentation","license":"Python-2.0","provenance":metadata,"notices":texts}));
    Ok(notices)
}

fn verified_types_supplement(workspace:&Path,metadata:&Value)->Result<(),String> {
    if metadata["schema_version"]!=1 || metadata["developer_only"]!=true || metadata["runtime_python_dependency"]!=false
        || metadata["version"]!="3.14.8" || metadata["origin"]!="selected-interpreter-installed-stdlib"
        || metadata["upstream_archive_verified"]!=false
        || !metadata["reference"].as_str().is_some_and(|s|s.starts_with("3.14.8 ")&&s.contains("8e6e75d"))
        || metadata["source_url"]!="https://github.com/python/cpython/blob/v3.14.8/Lib/types.py"
        || metadata["builtin_docs_source_url"]!="https://github.com/python/cpython/tree/v3.14.8/Objects"
        || metadata["license_url"]!="https://docs.python.org/3.14/license.html" || metadata["license"]!="Python-2.0"
        || metadata["selection"]!=json!({"class":"DynamicClassAttribute","line":189,"end_line":250,"text_lf_sha256":"85d47879fb32267dd661f19d50c63ab838d6d211cbd6063b74a115041698dc58"})
        || metadata["builtin_doc_types"]!=json!(["NoneType","NotImplementedType","Bool","Int","Float","Str","Bytes","Tuple","FrozenSet"])
        || metadata["builtin_docs_values_sha256"]!="4ed3270dd80fe615d7f4fbbbe8449f666c15d3d3f25993f8241f1e35da794fae"
    { return Err("CPython types supplement provenance contract mismatch".into()); }
    for (name,path,pinned_lf) in [
        ("source","crates/compiler/src/compat_stdlib/types_3_14_8.py",Some("8c54d3d5ffc1d1204237e6c69b25c27c7b05b483128f185eeed9ba7ef2229ac2")),
        ("generator","crates/compiler/src/compat_stdlib/generate_reference.py",None),
        ("builtin_docs","crates/web-compat-runtime/src/builtin_docs.rs",Some("c9529073d3d76538998a9d67465ff4d23b0693ce6f22398fcaf04e9df131e444")),
        ("license","crates/compiler/src/compat_stdlib/LICENSE.txt",Some("939d8e9fa591cbaff0d51e777edb4c1002045d2600ce43a1ae28530cecfc5b88")),
    ] {
        let record=&metadata["files"][name];
        let bytes=fs::read(workspace.join(path)).map_err(|error|error.to_string())?;
        let actual_lf=sha256(&normalized_lf(&bytes)?);
        if record["path"].as_str()!=path.strip_prefix("crates/") || record["sha256"].as_str()!=Some(sha256(&bytes).as_str())
            || record["lf_sha256"].as_str()!=Some(actual_lf.as_str())
            || pinned_lf.is_some_and(|expected|expected!=actual_lf)
        { return Err(format!("CPython types supplement raw/LF SHA256 mismatch: {path}")); }
    }
    let source=fs::read_to_string(workspace.join("crates/compiler/src/compat_stdlib/types_3_14_8.py")).map_err(|error|error.to_string())?.replace("\r\n","\n");
    let selection=source.lines().skip(188).take(62).collect::<Vec<_>>().join("\n");
    if sha256(selection.as_bytes())!="85d47879fb32267dd661f19d50c63ab838d6d211cbd6063b74a115041698dc58" {
        return Err("CPython DynamicClassAttribute source selection differs".into());
    }
    Ok(())
}

fn normalized_lf(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(std::str::from_utf8(bytes)
        .map_err(|error| error.to_string())?
        .replace("\r\n", "\n")
        .into_bytes())
}
fn verified_sre_unicode(workspace: &Path, metadata: &Value) -> Result<(), String> {
    if metadata["schema_version"] != 1
        || metadata["developer_only"] != true
        || metadata["runtime_python_dependency"] != false
        || metadata["ucd"] != "16.0.0"
        || !metadata["reference"]
            .as_str()
            .is_some_and(|s| s.starts_with("3.14.8 ") && s.contains("8e6e75d"))
        || metadata["generator"] != "web-compat-runtime/tests/generate_sre_unicode.py"
        || metadata["generated_file"] != "web-compat-runtime/src/sre/unicode_data.rs"
        || metadata["table_lengths"]
            != json!({"DECIMAL":71,"DIGIT":90,"SPACE":10,"WORD":771,"CASED":131,
                      "UPPERCASE":656,"LOWERCASE":675,"LOWER":1460,"UPPER":1552})
        || metadata["license"]["spdx"] != "Unicode-3.0"
        || metadata["license"]["file"] != "compat/web/licenses/Unicode-3.0.txt"
        || metadata["license"]["source_url"] != "https://www.unicode.org/license.txt"
        || metadata["license"]["sha256"]
            != "e7a93b009565cfce55919a381437ac4db883e9da2126fa28b91d12732bc53d96"
    {
        return Err(
            "SRE Unicode provenance does not match the pinned extraction/license contract".into(),
        );
    }
    // The UnicodeData SHA describes upstream provenance. The generator reads
    // actual pinned CPython property/casing tables, not this upstream text.
    let sources = metadata["sources"]
        .as_array()
        .ok_or("missing SRE Unicode sources")?;
    if sources.len() != 3
        || sources[0]["url"] != "https://github.com/python/cpython/blob/v3.14.8/Modules/_sre/sre.c"
        || sources[0]["role"] != "actual CPython Unicode casing predicates used by the extractor"
        || sources[1]["url"]
            != "https://github.com/python/cpython/blob/v3.14.8/Objects/unicodectype.c"
        || sources[1]["role"] != "case-map first-codepoint and character-property semantics"
        || sources[2]["url"] != "https://www.unicode.org/Public/16.0.0/ucd/UnicodeData.txt"
        || sources[2]["sha256"]
            != "ff58e5823bd095166564a006e47d111130813dcf8bf234ef79fa51a870edb48f"
        || sources[2]["role"]
            != "upstream Unicode16 provenance; extractor uses pinned CPython tables rather than parsing this file"
    {
        return Err(
            "SRE upstream Unicode provenance must distinguish the actual CPython extractor".into(),
        );
    }
    for (path, raw, lf) in [
        (
            "crates/web-compat-runtime/tests/generate_sre_unicode.py",
            "generator_sha256",
            "generator_lf_sha256",
        ),
        (
            "crates/web-compat-runtime/src/sre/unicode_data.rs",
            "generated_sha256",
            "generated_lf_sha256",
        ),
    ] {
        let bytes = fs::read(workspace.join(path)).map_err(|error| error.to_string())?;
        if metadata[raw].as_str() != Some(sha256(&bytes).as_str())
            || metadata[lf].as_str() != Some(sha256(&normalized_lf(&bytes)?).as_str())
        {
            return Err(format!(
                "SRE Unicode artifact raw/LF SHA256 mismatch: {path}"
            ));
        }
    }
    let bytes = fs::read(workspace.join("third-party/unicode/Unicode-3.0.txt"))
        .map_err(|error| error.to_string())?;
    if metadata["license"]["sha256"].as_str() != Some(sha256(&bytes).as_str()) {
        return Err("SRE Unicode license SHA256 mismatch".into());
    }
    let table = fs::read(workspace.join("crates/web-compat-runtime/src/sre/unicode_data.rs"))
        .map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&table).map_err(|error| error.to_string())?;
    for (name, expected) in [
        ("DECIMAL", 71),
        ("SPACE", 10),
        ("WORD", 771),
        ("CASED", 131),
        ("LOWER", 1460),
        ("UPPER", 1552),
    ] {
        let prefix = format!("pub const {name}: &[(u32, u32)] = &[");
        let body = text
            .split_once(&prefix)
            .and_then(|(_, body)| body.split_once("];"))
            .ok_or_else(|| format!("SRE Unicode table declaration missing: {name}"))?
            .0;
        if body
            .lines()
            .filter(|line| line.trim_start().starts_with("(0x"))
            .count()
            != expected
        {
            return Err(format!("SRE Unicode table count mismatch: {name}"));
        }
    }
    Ok(())
}

fn verified_unicode_identifiers(workspace: &Path, metadata: &Value) -> Result<(), String> {
    if metadata["SchemaVersion"] != 1
        || metadata["UnicodeVersion"] != "16.0.0"
        || metadata["Ranges"] != json!({"START":685,"CONTINUE":800})
        || metadata["Source"]
            != "https://www.unicode.org/Public/16.0.0/ucd/DerivedCoreProperties.txt"
        || metadata["License"] != "Unicode-3.0"
        || metadata["Output"] != "web-compat-runtime/src/slots/identifiers.rs"
        || metadata["LicenseFile"] != "compat/web/licenses/Unicode-3.0.txt"
        || metadata["LicenseSha256"]
            != "e7a93b009565cfce55919a381437ac4db883e9da2126fa28b91d12732bc53d96"
    {
        return Err(
            "Unicode identifier data provenance does not match the pinned data/license contract"
                .into(),
        );
    }
    for (path, key) in [
        (
            "crates/web-compat-runtime/src/slots/identifiers.rs",
            "OutputSha256",
        ),
        ("tools/build-support/v180-r1/host-source/scripts/generate-unicode-identifiers.py", "GeneratorSha256"),
        ("third-party/unicode/Unicode-3.0.txt", "LicenseSha256"),
    ] {
        let bytes = fs::read(workspace.join(path)).map_err(|error| error.to_string())?;
        if metadata[key].as_str() != Some(sha256(&bytes).as_str()) {
            return Err(format!("Unicode generated data SHA256 mismatch: {path}"));
        }
    }
    Ok(())
}

fn pinned(toolchain: &str, binary: &str) -> Command {
    let rustup = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".cargo"))
        })
        .map(|home| {
            home.join("bin").join(if cfg!(windows) {
                "rustup.exe"
            } else {
                "rustup"
            })
        })
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("rustup"));
    let mut command = Command::new(rustup);
    command.args(["run", toolchain, binary]);
    command
}
fn output(command: &mut Command) -> Result<String, String> {
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(format!(
            "{command:?} failed: {}",
            String::from_utf8_lossy(&stderr)
        ));
    }
    String::from_utf8(stdout).map_err(|error| error.to_string())
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("metadata string {key} is missing"))
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value[key]
        .as_array()
        .ok_or_else(|| format!("metadata array {key} is missing"))
}
fn native_graph(metadata: &Value) -> Result<BTreeSet<String>, String> {
    let members = array(metadata, "workspace_members")?
        .iter()
        .map(|id| id.as_str().ok_or("invalid workspace member"))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let packages = array(metadata, "packages")?;
    let mut queue = VecDeque::new();
    for name in ROOTS {
        let roots = packages
            .iter()
            .filter(|package| {
                package["name"] == name
                    && package["id"]
                        .as_str()
                        .is_some_and(|id| members.contains(id))
            })
            .collect::<Vec<_>>();
        if roots.len() != 1 {
            return Err(format!("native root {name} is not unique in the workspace"));
        }
        queue.push_back(string(roots[0], "id")?.to_owned());
    }
    let nodes = array(&metadata["resolve"], "nodes")?
        .iter()
        .map(|node| Ok((string(node, "id")?, node)))
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    let mut visited = BTreeSet::new();
    while let Some(id) = queue.pop_front() {
        if !visited.insert(id.clone()) {
            continue;
        }
        let node = nodes
            .get(id.as_str())
            .ok_or("resolved dependency node missing")?;
        for dependency in array(node, "deps")? {
            let kinds = array(dependency, "dep_kinds")?;
            if kinds
                .iter()
                .any(|kind| kind["kind"].is_null() || kind["kind"] == "build")
            {
                queue.push_back(string(dependency, "pkg")?.to_owned());
            }
        }
    }
    Ok(visited)
}
fn notice_name(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    ["LICENSE", "LICENCE", "NOTICE", "COPYRIGHT"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}
fn collect_notice_files(
    root: &Path,
    directory: &Path,
    notice_directory: bool,
    files: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let canonical = fs::canonicalize(&path).map_err(|error| error.to_string())?;
        if !canonical.starts_with(fs::canonicalize(root).map_err(|error| error.to_string())?) {
            return Err(format!(
                "notice discovery escapes package: {}",
                path.display()
            ));
        }
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            collect_notice_files(
                root,
                &path,
                notice_directory || notice_name(&entry.file_name()),
                files,
            )?;
        } else if kind.is_file() && (notice_directory || notice_name(&entry.file_name())) {
            files.insert(path);
        }
    }
    Ok(())
}
fn copy_notice(
    source: &Path,
    destination: &Path,
    relative: &Path,
    origin: &str,
) -> Result<Value, String> {
    write_notice(
        destination,
        relative,
        &fs::read(source).map_err(|error| format!("{}: {error}", source.display()))?,
        origin,
    )
}

struct NoticeSupplement {
    license: &'static str,
    revision: &'static str,
    file: &'static str,
    sha256: &'static str,
    url: &'static str,
    kind: &'static str,
}
fn supplement(name: &str, version: &str) -> Option<NoticeSupplement> {
    match (name, version) {
        ("rustpython-format" | "rustpython-literal", "0.4.0") => Some(NoticeSupplement {
            license: "MIT",
            revision: "8dd2aea26778d8d6917770f8e32bea1b9cdc0ae8",
            file: "RustPython-Parser-0.4.0-LICENSE",
            sha256: "0dfeb72ba967794c4ea067b6e67798aefde4fd4cdb10f1882fe1163d2652434d",
            url: "https://raw.githubusercontent.com/RustPython/Parser/8dd2aea26778d8d6917770f8e32bea1b9cdc0ae8/LICENSE",
            kind: "original-upstream-revision-license",
        }),
        ("hexf-parse", "0.2.1") => Some(NoticeSupplement {
            license: "CC0-1.0",
            revision: "4225763d744183d720f575ae96d04161b4d08ea0",
            file: "CC0-1.0.txt",
            sha256: "a2010f343487d3f7618affe54f789f5487602331c0a8d03f49e9a7c547cf0499",
            url: "https://creativecommons.org/publicdomain/zero/1.0/legalcode.txt",
            kind: "canonical-license-text-with-original-registry-declaration",
        }),
        (
            "unic-char-property" | "unic-char-range" | "unic-common" | "unic-ucd-version",
            "0.9.0",
        ) => Some(NoticeSupplement {
            license: "MIT/Apache-2.0",
            revision: "5878605364af97a3358368a6eaef02104af2e016",
            file: "UNIC-5878605364af97a3358368a6eaef02104af2e016-LICENSE-MIT",
            sha256: "23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3",
            url: "https://raw.githubusercontent.com/open-i18n/rust-unic/5878605364af97a3358368a6eaef02104af2e016/LICENSE-MIT",
            kind: "original-upstream-revision-license",
        }),
        ("unic-ucd-category", "0.9.0") => Some(NoticeSupplement {
            license: "MIT/Apache-2.0",
            revision: "8a6ce83063d90b91ae2ce59eddb803edd393fca9",
            file: "UNIC-8a6ce83063d90b91ae2ce59eddb803edd393fca9-LICENSE-MIT",
            sha256: "23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3",
            url: "https://raw.githubusercontent.com/open-i18n/rust-unic/8a6ce83063d90b91ae2ce59eddb803edd393fca9/LICENSE-MIT",
            kind: "original-upstream-revision-license",
        }),
        _ => None,
    }
}
fn verified_supplement(
    workspace: &Path,
    specification: &NoticeSupplement,
) -> Result<PathBuf, String> {
    verified_supplement_file(workspace, specification.file, specification.sha256)
}
fn verified_supplement_file(
    workspace: &Path,
    filename: &str,
    expected_sha256: &str,
) -> Result<PathBuf, String> {
    let root = workspace.join("third-party/native-notices");
    let file = root.join(filename);
    let actual = fs::canonicalize(&file).map_err(|error| error.to_string())?;
    if !actual.starts_with(fs::canonicalize(&root).map_err(|error| error.to_string())?) {
        return Err("supplemental notice escapes its pinned directory".into());
    }
    if sha256(&fs::read(&actual).map_err(|error| error.to_string())?) != expected_sha256 {
        return Err(format!("supplemental notice SHA256 mismatch: {filename}"));
    }
    Ok(actual)
}
fn supplement_notices(
    workspace: &Path,
    package: &Value,
    package_root: &Path,
    destination: &Path,
    directory: &Path,
) -> Result<Option<Vec<Value>>, String> {
    let Some(specification) = supplement(string(package, "name")?, string(package, "version")?)
    else {
        return Ok(None);
    };
    if string(package, "license")? != specification.license {
        return Err("supplemental notice license no longer matches package metadata".into());
    }
    let vcs: Value = serde_json::from_slice(
        &fs::read(package_root.join(".cargo_vcs_info.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    if vcs["git"]["sha1"].as_str() != Some(specification.revision) {
        return Err("supplemental notice upstream revision no longer matches package".into());
    }
    let file = verified_supplement(workspace, &specification)?;
    let mut license = copy_notice(
        &file,
        destination,
        &directory.join(specification.file),
        specification.url,
    )?;
    license["notice_kind"] = json!(specification.kind);
    license["upstream_revision"] = json!(specification.revision);
    let mut declaration = copy_notice(
        &package_root.join("Cargo.toml.orig"),
        destination,
        &directory.join("Cargo.toml.orig"),
        "registry package original Cargo.toml license declaration",
    )?;
    declaration["notice_kind"] = json!("original-registry-license-declaration");
    let mut notices = vec![license, declaration];
    if string(package, "name")?.starts_with("unic-") {
        for (suffix, expected) in [
            (
                "LICENSE-APACHE",
                "a60eea817514531668d7e00765731449fe14d059d3249e0bc93b36de45f759f2",
            ),
            (
                "COPYRIGHT.md",
                "f5c342c49f3ac804f3e8e7bb62a8040a44c50d47bb36902b1abd13f66a1adf8b",
            ),
            (
                "AUTHORS",
                "2748c1a1fba7616917c61d455e8d715ab952671ead63f2026ad0124410596b09",
            ),
        ] {
            let filename = format!("UNIC-{}-{suffix}", specification.revision);
            let source = verified_supplement_file(workspace, &filename, expected)?;
            let url = format!(
                "https://raw.githubusercontent.com/open-i18n/rust-unic/{}/{suffix}",
                specification.revision
            );
            let mut notice = copy_notice(&source, destination, &directory.join(filename), &url)?;
            notice["notice_kind"] = json!("original-upstream-revision-notice");
            notice["upstream_revision"] = json!(specification.revision);
            notices.push(notice);
        }
    }
    Ok(Some(notices))
}
fn write_notice(
    destination: &Path,
    relative: &Path,
    bytes: &[u8],
    origin: &str,
) -> Result<Value, String> {
    if relative
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err("notice output must stay within its destination".into());
    }
    let path = destination.join(relative);
    fs::create_dir_all(path.parent().ok_or("notice has no parent")?)
        .map_err(|error| error.to_string())?;
    fs::write(path, bytes).map_err(|error| error.to_string())?;
    Ok(
        json!({ "path": relative.to_string_lossy().replace('\\', "/"),
        "source_path": origin, "sha256": sha256(bytes), "bytes": bytes.len() }),
    )
}
fn sqlite_notice(bytes: &[u8]) -> Result<(usize, usize), String> {
    let marker = b"The author disclaims copyright to this source code.";
    let offset = bytes
        .windows(marker.len())
        .position(|part| part == marker)
        .ok_or("SQLite copyright disclaimer is missing")?;
    let start = bytes[..offset]
        .windows(2)
        .rposition(|part| part == b"/*")
        .ok_or("SQLite copyright comment has no start")?;
    let end = offset
        + bytes[offset..]
            .windows(2)
            .position(|part| part == b"*/")
            .ok_or("SQLite copyright comment has no end")?
        + 2;
    Ok((start, end))
}

// SHA256 uses only std so this packaging executable needs no new Cargo dependency.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_supplement_preserves_original_psf_and_selected_source_and_rejects_tampering() {
        let workspace=Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let metadata:Value=serde_json::from_slice(&fs::read(workspace.join("crates/compiler/src/compat_stdlib/TYPES_REFERENCE.json")).unwrap()).unwrap();
        verified_types_supplement(workspace,&metadata).unwrap();
        for key in ["schema_version","reference","runtime_python_dependency","version","origin","upstream_archive_verified","selection","source_url","builtin_doc_types","builtin_docs_values_sha256","license"] {
            let mut changed=metadata.clone(); changed[key]=Value::Null;
            assert!(verified_types_supplement(workspace,&changed).is_err(),"{key}");
        }
        for key in ["source","generator","builtin_docs","license"] {
            for field in ["path","sha256","lf_sha256"] {
                let mut changed=metadata.clone();changed["files"][key][field]="changed".into();
                assert!(verified_types_supplement(workspace,&changed).is_err(),"{key}.{field}");
            }
        }
        let directory=env::temp_dir().join(format!("pyrustc-types-supplement-notices-{}",std::process::id()));
        assert!(!directory.exists()); fs::create_dir_all(&directory).unwrap();
        let records=generated_data_notices(workspace,&directory).unwrap();
        assert_eq!(records.len(),4); assert_eq!(records[3]["provenance"],metadata);
        for (source,target) in [
            ("crates/compiler/src/compat_stdlib/LICENSE.txt","LICENSE.txt"),
            ("crates/compiler/src/compat_stdlib/types_3_14_8.py","types_3_14_8.py"),
            ("crates/web-compat-runtime/src/builtin_docs.rs","builtin_docs.rs"),
        ] { assert_eq!(fs::read(workspace.join(source)).unwrap(),fs::read(directory.join("generated-data/cpython-types-supplement").join(target)).unwrap()); }
        let isolated=directory.join("isolated");
        for key in ["source","generator","builtin_docs","license"] {
            let path = Path::new("crates").join(metadata["files"][key]["path"].as_str().unwrap());
            fs::create_dir_all(isolated.join(&path).parent().unwrap()).unwrap();
            fs::copy(workspace.join(&path),isolated.join(path)).unwrap();
        }
        verified_types_supplement(&isolated,&metadata).unwrap();
        for key in ["source","generator","builtin_docs","license"] {
            let path = isolated.join("crates").join(metadata["files"][key]["path"].as_str().unwrap());
            let original=fs::read(&path).unwrap();
            let mut modified=original.clone(); modified.push(b'!'); fs::write(&path,modified).unwrap();
            assert!(verified_types_supplement(&isolated,&metadata).is_err(),"actual {key}");
            fs::write(path,original).unwrap();
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn sre_unicode_notices_verify_raw_lf_schema_counts_and_copy_original_bytes() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let metadata_path = "crates/web-compat-runtime/SRE_UNICODE_REFERENCE.json";
        let original: Value =
            serde_json::from_slice(&fs::read(workspace.join(metadata_path)).unwrap()).unwrap();
        verified_sre_unicode(workspace, &original).unwrap();
        for key in [
            "schema_version",
            "developer_only",
            "runtime_python_dependency",
            "reference",
            "ucd",
            "generator",
            "generated_file",
            "generator_sha256",
            "generator_lf_sha256",
            "generated_sha256",
            "generated_lf_sha256",
            "table_lengths",
            "sources",
            "license",
        ] {
            let mut changed = original.clone();
            changed[key] = json!("incorrect SRE provenance");
            assert!(verified_sre_unicode(workspace, &changed).is_err(), "{key}");
        }
        let directory = env::temp_dir().join(format!("pyrustc-sre-notices-{}", std::process::id()));
        assert!(!directory.exists(), "test destination must be fresh");
        fs::create_dir_all(&directory).unwrap();
        let records = generated_data_notices(workspace, &directory).unwrap();
        assert_eq!(records.len(), 4);
        assert_eq!(records[0]["name"], "Unicode 16.0.0 decimal digit data");
        assert_eq!(records[1]["name"], "Unicode 16.0.0 identifier data");
        assert_eq!(records[2]["provenance"], original);
        for (source, target) in [
            (metadata_path, "generated-data/sre-unicode/provenance.json"),
            (
                "third-party/unicode/Unicode-3.0.txt",
                "generated-data/sre-unicode/Unicode-3.0.txt",
            ),
        ] {
            assert_eq!(
                fs::read(workspace.join(source)).unwrap(),
                fs::read(directory.join(target)).unwrap()
            );
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn sre_unicode_notice_verification_rejects_modified_actual_input_bytes() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let original: Value = serde_json::from_slice(
            &fs::read(workspace.join("crates/web-compat-runtime/SRE_UNICODE_REFERENCE.json")).unwrap(),
        )
        .unwrap();
        let directory =
            env::temp_dir().join(format!("pyrustc-sre-notices-inputs-{}", std::process::id()));
        assert!(!directory.exists(), "test workspace must be fresh");
        let paths = [
            "crates/web-compat-runtime/tests/generate_sre_unicode.py",
            "crates/web-compat-runtime/src/sre/unicode_data.rs",
            "third-party/unicode/Unicode-3.0.txt",
        ];
        for path in paths {
            let target = directory.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, fs::read(workspace.join(path)).unwrap()).unwrap();
        }
        verified_sre_unicode(&directory, &original).unwrap();
        for path in paths {
            let original_bytes = fs::read(workspace.join(path)).unwrap();
            let mut modified = original_bytes.clone();
            modified.extend_from_slice(b"modified original bytes");
            fs::write(directory.join(path), modified).unwrap();
            assert!(
                verified_sre_unicode(&directory, &original).is_err(),
                "{path}"
            );
            fs::write(directory.join(path), original_bytes).unwrap();
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn generated_unicode_notices_are_bound_to_data_generator_and_license_bytes() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let original: Value = serde_json::from_slice(
            &fs::read(workspace.join("third-party/unicode/unicode-decimal.json")).unwrap(),
        )
        .unwrap();
        verified_unicode_decimal(workspace, &original).unwrap();
        for key in ["OutputSha256", "GeneratorSha256", "LicenseSha256"] {
            let mut changed = original.clone();
            changed[key] = json!("incorrect artifact digest");
            assert!(
                verified_unicode_decimal(workspace, &changed).is_err(),
                "{key}"
            );
        }
        let original: Value = serde_json::from_slice(
            &fs::read(workspace.join("third-party/unicode/unicode-identifiers.json")).unwrap(),
        )
        .unwrap();
        verified_unicode_identifiers(workspace, &original).unwrap();
        for key in [
            "OutputSha256",
            "GeneratorSha256",
            "LicenseSha256",
            "Source",
            "Ranges",
        ] {
            let mut changed = original.clone();
            changed[key] = json!("incorrect identifier data provenance");
            assert!(
                verified_unicode_identifiers(workspace, &changed).is_err(),
                "{key}"
            );
        }
    }
    #[test]
    fn missing_archive_notices_are_bound_to_exact_versions_revisions_and_text_hashes() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        for (name, version) in [
            ("hexf-parse", "0.2.1"),
            ("rustpython-format", "0.4.0"),
            ("rustpython-literal", "0.4.0"),
            ("unic-char-property", "0.9.0"),
            ("unic-char-range", "0.9.0"),
            ("unic-common", "0.9.0"),
            ("unic-ucd-version", "0.9.0"),
            ("unic-ucd-category", "0.9.0"),
        ] {
            let mut specification = supplement(name, version).unwrap();
            assert!(verified_supplement(workspace, &specification).is_ok());
            specification.sha256 = "not-the-pinned-original-text";
            assert!(
                verified_supplement(workspace, &specification)
                    .unwrap_err()
                    .contains("SHA256 mismatch")
            );
        }
        assert!(supplement("hexf-parse", "0.2.2").is_none());
        assert!(supplement("unrecognized-crate", "0.4.0").is_none());
    }
    #[test]
    fn sha256_matches_published_short_and_multiblock_vectors() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
    #[test]
    fn sqlite_disclaimer_is_an_unmodified_byte_slice() {
        let bytes = b"header\r\n/*\r\n** The author disclaims copyright to this source code.\r\n** blessing\r\n*/\r\ncode";
        let (start, end) = sqlite_notice(bytes).unwrap();
        assert_eq!(
            &bytes[start..end],
            b"/*\r\n** The author disclaims copyright to this source code.\r\n** blessing\r\n*/"
        );
        assert!(sqlite_notice(b"no disclaimer").is_err());
    }
    #[test]
    fn graph_keeps_build_edges_and_excludes_dev_only_and_compiler_roots() {
        let mut packages = ROOTS
            .iter()
            .map(|name| json!({"id":name,"name":name}))
            .collect::<Vec<_>>();
        packages.extend([
            json!({"id":"build","name":"build"}),
            json!({"id":"dev","name":"dev"}),
            json!({"id":"compiler","name":"pyrustc"}),
        ]);
        let mut nodes = ROOTS
            .iter()
            .map(|name| json!({"id":name,"deps":[]}))
            .collect::<Vec<_>>();
        nodes[0]["deps"] = json!([
            {"pkg":"build","dep_kinds":[{"kind":"build"}]},
            {"pkg":"dev","dep_kinds":[{"kind":"dev"}]}
        ]);
        nodes.extend([
            json!({"id":"build","deps":[]}),
            json!({"id":"dev","deps":[]}),
            json!({"id":"compiler","deps":[]}),
        ]);
        let selected = native_graph(
            &json!({"packages":packages,"workspace_members":ROOTS,"resolve":{"nodes":nodes}}),
        )
        .unwrap();
        assert_eq!(selected.len(), ROOTS.len() + 1);
        assert!(
            selected.contains("build")
                && !selected.contains("dev")
                && !selected.contains("compiler")
        );
    }
}

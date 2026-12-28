"""Stage the V178 HTTP timer export on the restored V177 native source."""

import argparse
from pathlib import Path
from shutil import copytree, copyfile


def change(path, before, after, expected=1):
    source = path.read_text(encoding="utf-8")
    if source.count(before) != expected:
        raise ValueError(f"V177 source shape changed at {path.name}: {before}")
    path.write_text(source.replace(before, after), encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native_source", type=Path)
    parser.add_argument("worktree", type=Path)
    args = parser.parse_args()
    copytree(args.native_source, args.worktree)
    shared_parser = args.worktree.parent / "compiler/src"
    shared_parser.mkdir(parents=True, exist_ok=True)
    for name in ("parsing.rs", "parsing_depth.rs"):
        target = shared_parser / name
        original = args.native_source.parent / "compiler/src" / name
        if target.exists() and target.read_bytes() != original.read_bytes():
            raise ValueError(f"Different staged parser source at {target}")
        copyfile(original, target)
    src = args.worktree / "src"
    change(src / "hir.rs", "    AwaitHttpWrite,\n", "    AwaitHttpWrite,\n    AwaitHttpSleep,\n")
    change(src / "hir.rs", "            Self::AwaitHttpWrite => &[Ty::Bytes],",
           "            Self::AwaitHttpWrite => &[Ty::Bytes],\n            Self::AwaitHttpSleep => &[Ty::Int],")
    change(src / "hir.rs", "            Self::WriteNewFile => Ty::Int,",
           "            Self::WriteNewFile => Ty::Int,\n            Self::AwaitHttpSleep => Ty::None,")
    change(src / "hir.rs", '            "__pyrustc_http_write" => Some(IoKind::AwaitHttpWrite),',
           '            "__pyrustc_http_write" => Some(IoKind::AwaitHttpWrite),\n'
           '            "__pyrustc_http_sleep" => Some(IoKind::AwaitHttpSleep),')
    change(src / "backend/io.rs", "IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite",
           "IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite | IoKind::AwaitHttpSleep")
    change(src / "mir.rs", "mod http_host;", "mod http_host;\nmod http_timer;")
    change(src / "mir.rs", "    pub fn has_http_host_await", "    pub fn emit_http_timer(&self) -> Result<String, String> {\n"
           "        http_timer::emit(self)\n    }\n\n    pub fn has_http_host_await")
    change(src / "mir.rs", "IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite",
           "IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite | IoKind::AwaitHttpSleep")
    change(src / "mir/suspension.rs", "    HttpWrite,", "    HttpWrite,\n    HttpSleep,")
    change(src / "mir/suspension.rs", "        Fallible::NativeIo(IoKind::AwaitHttpWrite, _) => Some(SuspensionKind::HttpWrite),",
           "        Fallible::NativeIo(IoKind::AwaitHttpWrite, _) => Some(SuspensionKind::HttpWrite),\n"
           "        Fallible::NativeIo(IoKind::AwaitHttpSleep, _) => Some(SuspensionKind::HttpSleep),")
    change(src / "main.rs", '"--emit=suspension" | "--emit=http" =>',
           '"--emit=suspension" | "--emit=http" | "--emit=http-timer" =>')
    change(src / "main.rs", '            } else if args.emit.as_deref() == Some("suspension") {',
           '            } else if args.emit.as_deref() == Some("http-timer") {\n'
           '                print!("{}", verified.emit_http_timer()?);\n'
           '            } else if args.emit.as_deref() == Some("suspension") {')
    copyfile(Path(__file__).resolve().parents[1] / "web-runtime/native-http/http_timer_export.rs",
             src / "mir/http_timer.rs")


if __name__ == "__main__":
    main()

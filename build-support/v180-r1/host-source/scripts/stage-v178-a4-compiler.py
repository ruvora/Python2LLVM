"""Stage the JSON scratch safety correction on the verified V178 a3 compiler."""

import argparse
from pathlib import Path
from shutil import copyfile, copytree
import runpy


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native_source", type=Path)
    parser.add_argument("worktree", type=Path)
    args = parser.parse_args()
    copytree(args.native_source, args.worktree)
    shared = args.worktree.parent / "compiler/src"
    shared.mkdir(parents=True, exist_ok=True)
    for name in ("parsing.rs", "parsing_depth.rs"):
        original = args.native_source.parent / "compiler/src" / name
        current = shared / name
        if current.exists() and current.read_bytes() != original.read_bytes():
            raise ValueError(f"Different staged parser source at {current}")
        copyfile(original, current)
    change = runpy.run_path(str(Path(__file__).with_name("stage-v178-http-timer.py")))["change"]
    change(args.worktree / "src/backend.rs", """                | Fallible::JsonScalarRecordEncode(_, class), .. }) =>
                Some(self.plan.records()[class].params.len()),
""", """                | Fallible::JsonScalarRecordEncode(_, class), .. }) => {
                let shape = crate::hir::json_shape(self.plan.records(), class)
                    .expect("verified JSON scratch shape");
                Some(shape.leaf_types().len())
            }
""")


if __name__ == "__main__":
    main()

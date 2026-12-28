"""Small, source-only packaging regressions; no framework or compiler execution."""
from __future__ import annotations
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("checkpoint_freezer", ROOT / "scripts/freeze-compat-checkpoint.py")
freezer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(freezer)


class PackageSourceBundle(unittest.TestCase):
    def setUp(self):
        scratch = ROOT / "target/freeze-package-tests"
        scratch.mkdir(parents=True, exist_ok=True)
        self.temporary = tempfile.TemporaryDirectory(prefix="case-", dir=scratch)
        self.base = Path(self.temporary.name).resolve()
        self.assertTrue(self.base.is_relative_to(scratch.resolve()))
        self.inputs = self.base / "inputs"
        self.inputs.mkdir()
        self.root = self.inputs / "capture/roots/python"
        self.root.mkdir(parents=True)
        records = []
        for name, body, kind in [
            ("actual.py", b"answer = 42\r\n", "python-source"),
            ("actual.pyi", b"answer: int\r\n", "python-stub"),
            ("data/table.txt", "original \u03b1\r\n".encode(), "resource"),
        ]:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(body)
            records.append({"root_id": "python", "relative_path": name,
                            "sha256": hashlib.sha256(body).hexdigest(), "kind": kind, "package": "demo"})
        license = self.inputs / "capture/licenses/demo/LICENSE"
        license.parent.mkdir(parents=True)
        license.write_bytes(b"Original notice\r\nAll rights reserved.\r\n")
        self.data = {
            "schema_version": 1, "native_framework_support": False,
            "roots": [{"id": "python", "path": "capture/roots/python", "original_path": "C:\\original-not-available"}],
            "files": records,
            "source_tree_sha256": freezer.inventory_tree(records),
            "packages": [{"name": "demo", "version": "1.0", "source_tree_sha256": freezer.inventory_tree(records),
                          "provenance": {"license_files": [{"path": "capture/licenses/demo/LICENSE",
                                          "sha256": hashlib.sha256(license.read_bytes()).hexdigest()}]}}],
            "binary_extensions": [{"root_id": "python", "relative_path": "binaryonly/native.pyd",
                                   "path": "C:\\original-not-available\\native.pyd", "kind": "binary-extension",
                                   "sha256": hashlib.sha256(b"not copied or opened").hexdigest(), "loaded": False}],
        }
        self.inventory = self.inputs / "original-inventory.json"
        self.write_inventory()

    def tearDown(self):
        # This uniquely created directory is the only recursive cleanup target.
        self.assertTrue(self.base.is_relative_to((ROOT / "target/freeze-package-tests").resolve()))
        self.temporary.cleanup()

    def write_inventory(self):
        self.inventory.write_bytes((json.dumps(self.data, ensure_ascii=False, indent=2) + "\n").encode())

    def reject(self, data, pattern):
        self.inventory.write_text(json.dumps(data), encoding="utf-8")
        with self.assertRaisesRegex((ValueError, OSError), pattern):
            freezer.package_source_plan(self.inventory)

    def test_byte_identical_inventory_sources_stubs_licenses_and_relocated_ledger(self):
        before = self.inventory.read_bytes()
        context = self.base / "context"
        info, records = freezer.freeze_package_sources(self.inventory, context)
        bundle = context / "build-inputs/package-sources"
        self.assertEqual(self.inventory.read_bytes(), before)
        self.assertEqual((bundle / "inventory.json").read_bytes(), before)
        self.assertEqual(info["OriginalInventorySha256"], hashlib.sha256(before).hexdigest())
        self.assertEqual((info["Files"], info["Packages"], info["PythonStubFiles"], info["BinaryExtensionsCopied"]), (3, 1, 1, 0))
        self.assertFalse(info["OriginalFrameworksExecuted"])
        self.assertTrue((bundle / "capture/roots/python/binaryonly").is_dir())
        self.assertFalse((bundle / "capture/roots/python/binaryonly/native.pyd").exists())
        for row in records:
            body = (context / row["Path"]).read_bytes()
            self.assertEqual(hashlib.sha256(body).hexdigest(), row["Sha256"])
            self.assertEqual(len(body), row["Bytes"])
        moved = self.base / "moved"
        shutil.copytree(bundle, moved)
        _, plan, _ = freezer.package_source_plan(moved / "inventory.json")
        self.assertTrue(all(source.resolve().is_relative_to(moved) for source, _, _ in plan))
        (moved / "capture/roots/python/actual.pyi").write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "SHA256 mismatch"):
            freezer.package_source_plan(moved / "inventory.json")

    def test_parent_absolute_windows_drive_and_backslash_paths_are_rejected(self):
        for value in ["../outside.py", "/outside.py", "C:/outside.py", "C:outside.py", "..\\outside.py", "a/../outside.py", "a//b.py", "./file.py"]:
            with self.subTest(path=value):
                data = copy.deepcopy(self.data)
                data["files"][0]["relative_path"] = value
                self.reject(data, "relative path|traversal")
        for location in ["root", "license", "binary"]:
            with self.subTest(location=location):
                data = copy.deepcopy(self.data)
                if location == "root":
                    data["roots"][0]["path"] = "../outside"
                elif location == "license":
                    data["packages"][0]["provenance"]["license_files"][0]["path"] = "../outside"
                else:
                    data["binary_extensions"][0]["relative_path"] = "../outside.pyd"
                self.reject(data, "relative path|traversal")

    def test_file_tree_package_and_license_hashes_and_duplicate_records_are_checked(self):
        for location in ["file", "tree", "package", "license"]:
            with self.subTest(location=location):
                data = copy.deepcopy(self.data)
                if location == "file":
                    data["files"][0]["sha256"] = "0" * 64
                elif location == "tree":
                    data["source_tree_sha256"] = "0" * 64
                elif location == "package":
                    data["packages"][0]["source_tree_sha256"] = "0" * 64
                else:
                    data["packages"][0]["provenance"]["license_files"][0]["sha256"] = "0" * 64
                self.reject(data, "SHA256 mismatch")
        data = copy.deepcopy(self.data)
        data["files"].append(data["files"][0].copy())
        self.reject(data, "duplicate")

    def test_escaping_symlink_is_rejected_even_when_its_bytes_match_the_hash(self):
        outside = self.inputs / "outside.py"
        outside.write_bytes((self.root / "actual.py").read_bytes())
        linked = self.root / "link.py"
        try:
            linked.symlink_to(outside)
        except OSError as error:
            self.skipTest(f"host cannot create symlink: {error}")
        data = copy.deepcopy(self.data)
        data["files"][0]["relative_path"] = "link.py"
        self.reject(data, "escapes")


if __name__ == "__main__":
    unittest.main()

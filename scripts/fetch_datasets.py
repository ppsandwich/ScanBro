#!/usr/bin/env python3
"""Fetch open public 1D barcode datasets into ./datasets/ for `scanbro-bench --dataset`.

Usage:
  python3 scripts/fetch_datasets.py --zxing          # Fetch zxing-cpp 1D + negative real image corpus
  python3 scripts/fetch_datasets.py --info           # Print WWU Muenster & ArTe-Lab dataset setup instructions
"""

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATASETS_DIR = ROOT / "datasets"

ZXING_1D_AND_NEG_FOLDERS = [
    "test/samples/ean13-1",
    "test/samples/ean13-2",
    "test/samples/ean8-1",
    "test/samples/upca-1",
    "test/samples/upca-2",
    "test/samples/upce-1",
    "test/samples/upce-2",
    "test/samples/code128-1",
    "test/samples/code128-2",
    "test/samples/code39-1",
    "test/samples/code39-2",
    "test/samples/code93-1",
    "test/samples/itf-1",
    "test/samples/itf-2",
    "test/samples/codabar-1",
    "test/samples/codabar-2",
    "test/samples/none-1",
    "test/samples/none-2",
]


def fetch_zxing(dest: Path) -> None:
    tmp_repo = DATASETS_DIR / "_zxing_sparse_tmp"
    if tmp_repo.exists():
        shutil.rmtree(tmp_repo)
    DATASETS_DIR.mkdir(parents=True, exist_ok=True)

    print("Sparse-cloning zxing-cpp 1D + negative sample corpus (Apache-2.0)...")
    subprocess.run(
        [
            "git",
            "clone",
            "--depth=1",
            "--filter=blob:none",
            "--sparse",
            "https://github.com/zxing-cpp/zxing-cpp.git",
            str(tmp_repo),
        ],
        check=True,
    )
    subprocess.run(
        ["git", "-C", str(tmp_repo), "sparse-checkout", "set", *ZXING_1D_AND_NEG_FOLDERS],
        check=True,
    )

    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(tmp_repo / "test" / "samples", dest)
    shutil.rmtree(tmp_repo)

    img_count = sum(
        1
        for p in dest.rglob("*")
        if p.suffix.lower() in {".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"}
    )
    print(f"Ready: {dest} ({img_count} real images across {len(ZXING_1D_AND_NEG_FOLDERS)} folders)")
    print(f"Run:   cargo run --release -p scanbro-bench -- --dataset {dest}")


def print_info() -> None:
    print(
        """Public 1D Barcode Datasets Supported by `scanbro-bench`:

1. ZXing-C++ Open 1D & False-Positive Corpus (Apache-2.0, auto-fetched):
   python3 scripts/fetch_datasets.py --zxing
   cargo run --release -p scanbro-bench -- --dataset datasets/zxing

2. WWU Muenster Barcode Database (~1,055 real mobile EAN/UPC photos):
   - Download from University of Muenster CVPR group (`BarcodeDB`)
   - Unpack into `datasets/wwu-muenster/` (filenames containing valid 13/8-digit EANs
     or paired `.txt` / `ground_truth.txt` files are auto-detected)
   - Run: cargo run --release -p scanbro-bench -- --dataset datasets/wwu-muenster

3. ArTe-Lab Medium & Rotated 1D Barcode Datasets (University of Insubria):
   - Unpack images + `GroundTruth/*.txt` into `datasets/arte-lab/`
   - Run: cargo run --release -p scanbro-bench -- --dataset datasets/arte-lab

4. InventBar / ParcelBar / Custom Physical Torture-Test Kit:
   - Create a CSV manifest (`path,expected_payload,group`) and run:
     cargo run --release -p scanbro-bench -- --manifest datasets/custom/manifest.csv
"""
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Fetch public 1D barcode evaluation datasets.")
    parser.add_argument("--zxing", action="store_true", help="Fetch zxing-cpp 1D + negative corpus")
    parser.add_argument("--info", action="store_true", help="Show instructions for all public datasets")
    args = parser.parse_args()

    if not args.zxing and not args.info:
        print_info()
        return 0
    if args.zxing:
        fetch_zxing(DATASETS_DIR / "zxing")
    if args.info:
        print_info()
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Build the H23 set in target/: two existing fixtures, the focus probe and the bare SCK probe.

Only writes this worktree's target/. Launches nothing and changes no permission.
"""
from pathlib import Path
import plistlib
import subprocess

ROOT = Path(__file__).resolve().parents[2]
SOURCES = Path(__file__).parent
COMMON = ['clang', '-arch', 'arm64', '-mmacosx-version-min=15.0', '-fobjc-arc', '-fblocks', '-Wall', '-Wextra',
          '-Werror', '-Wno-deprecated-declarations', '-framework', 'AppKit', '-framework', 'CoreGraphics']


def compile_to(source, target, *frameworks):
    target.parent.mkdir(parents=True, exist_ok=True)
    extra = [part for name in frameworks for part in ('-framework', name)]
    subprocess.run([*COMMON, *extra, str(SOURCES / source), '-o', str(target)], check=True)


def fixture(name, source, binary, identifier, *frameworks):
    contents = ROOT / f'target/{name}.app/Contents'
    compile_to(source, contents / 'MacOS' / binary, *frameworks)
    (contents / 'Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': identifier, 'CFBundleName': name, 'CFBundleExecutable': binary,
        'CFBundlePackageType': 'APPL', 'CFBundleVersion': '1', 'LSMinimumSystemVersion': '15.0',
        'NSHighResolutionCapable': True, 'LSAppNapIsDisabled': True}))
    subprocess.run(['codesign', '--force', '--sign', '-', str(contents.parent)], check=True, capture_output=True)


def main():
    fixture('H14CollectionFixture', 'h14_collection_app.m', 'MotiveCollectionFixture', 'local.motive.collectionfixture')
    fixture('H21CaptureFixture', 'h21_capture_app.m', 'MotiveH21CaptureFixture', 'local.motive.h21capturefixture', 'AVFoundation')
    compile_to('h15_focus_probe.m', ROOT / 'target/MotiveFocusProbe')
    compile_to('h23_sck_probe.m', ROOT / 'target/h23_sck_probe', 'ScreenCaptureKit', 'CoreMedia', 'CoreVideo')


if __name__ == '__main__':
    main()

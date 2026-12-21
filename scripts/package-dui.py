"""Package a Windows DUI runtime build with the BAT launcher and pinned shaders."""
import hashlib
import re
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
release = root / "target/release"
out = root / "dist"
archive = out / "DUI-v0.1-win64.zip"
files = {
    "vodka-dui.exe": release / "vodka.exe",
    "run-dui.bat": root / "scripts/run-dui.bat",
    "scripts/get-runtimes.ps1": root / "scripts/get-runtimes.ps1",
    "README.md": root / "README.md",
    "LICENSE": root / "LICENSE",
    "CHANGELOG.md": root / "CHANGELOG.md",
    "licenses/Archivo-OFL.txt": root / "crates/larp-overlay/assets/OFL.txt",
    "licenses/D3D12MA-LICENSE.txt": root / "crates/larp-gpu/d3d12ma/LICENSE.txt",
    "licenses/D3D12MA-NOTICES.txt": root / "crates/larp-gpu/d3d12ma/NOTICES.txt",
    "licenses/NIS-LICENSE.txt": root / "crates/larp-gpu/src/nis/LICENSE.txt",
    "licenses/VI-Ultrawide-CREDITS.txt": root / "crates/larp-ultrawide/CREDITS.txt",
}

# Include only the active pack. The compiler also emits retired replacements.
manifest = (root / "crates/larp-gpu/tests/v072_cache_compat.rs").read_text(encoding="utf-8")
pins = re.findall(r'(?m)^([a-f0-9]{64})  ([a-z0-9_./-]+)\s*$', manifest)
if len(set(name for _, name in pins)) != 183:
    raise SystemExit("Unexpected shader manifest")
for digest, name in pins:
    if ".." in name or name.startswith("/"):
        raise SystemExit(f"Invalid shader name {name}")
    path = release / "shader-replace" / name
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise SystemExit(f"Shader mismatch for {name}. Check DXC and rebuild.")
    files["shader-replace/" + name] = path

out.mkdir(exist_ok=True)
temp = archive.with_suffix(".part")
with zipfile.ZipFile(temp, "w", zipfile.ZIP_DEFLATED) as package:
    for name, path in files.items():
        package.write(path, name)
    package.writestr("vodka-portable.txt", b"")
with zipfile.ZipFile(temp) as package:
    for name, path in files.items():
        if package.read(name) != path.read_bytes():
            raise SystemExit(f"Archive verification failed for {name}")
temp.replace(archive)
checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
line = f"{checksum}  {archive.name}\n"
(out / "DUI-v0.1-SHA256SUMS.txt").write_bytes(line.encode("ascii"))
print(line.strip())

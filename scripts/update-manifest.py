"""从当前 workspace 的 Windows 安装包和可选 ZIP 生成并签名 latest.json。"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import tomllib
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

ROOT = Path(__file__).resolve().parents[1]


def zip_message(manifest, version):
    # 与宿主的 BTreeMap 一样按文件名排序；签名包含未经大小写转换的逐文件摘要。
    if (manifest["distribution"] != "zip" or manifest["layout"] != 2
            or manifest["version"] != version or manifest["target"] != "x86_64-pc-windows-msvc"):
        raise ValueError("ZIP 不是同版的 Windows x64 发行包")
    payload = ["zip", 2, version, manifest["target"], manifest["signer"], manifest["sha256"]]
    return json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def check_zip(archive, version, digest, public_key):
    with zipfile.ZipFile(archive) as package:
        entries = package.infolist()
        names = set(package.namelist())
        if (len(names) != len(entries) or len(names) + int(any("/" in name for name in names)) > 2048
                or sum(entry.file_size for entry in entries) > 256 << 20
                or any(not 0 < entry.file_size <= 128 << 20
                       or entry.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                       for entry in entries)
                or package.getinfo("manifest.json").file_size > 256 << 10):
            raise ValueError("ZIP 条目或展开量超限")
        manifest = json.loads(package.read("manifest.json"))
        message = zip_message(manifest, version)
        if manifest["signer"] == "UNSIGNED":
            # 未做 Windows 代码签名时，仍须证明此 ZIP 来自应用发布密钥，不能直接发布验收包。
            if not re.fullmatch("[0-9a-f]{128}", manifest.get("app_signature", "")):
                raise ValueError("缺少 ZIP 发行签名")
            try:
                public_key.verify(bytes.fromhex(manifest["app_signature"]), message)
            except InvalidSignature as error:
                raise ValueError("ZIP 发行签名无效") from error
            trust = ["-Unsigned"]
        elif re.fullmatch("[0-9A-F]{40}", manifest["signer"]) and "app_signature" not in manifest:
            trust = ["-CertificateThumbprint", manifest["signer"]]
        else:
            raise ValueError("ZIP 不是同版的正式发行包")
    # 两种正式包都复核逐文件摘要和 PE 版本；Windows 签名包另验 .zip.cat 及发布者。
    with TemporaryDirectory() as temp:
        subprocess.run([
            "powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned",
            "-File", str(ROOT / "scripts/switch-package.ps1"), "-Archive", str(archive),
            "-Sha256", digest, *trust,
            "-Destination", str(Path(temp) / "Island"),
        ], check=True, stdout=subprocess.DEVNULL)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--setup", type=Path)
    mode.add_argument("--sign-zip-manifest", type=Path, help="仅为打包脚本暂存的 ZIP 发行清单签名")
    parser.add_argument("--zip", type=Path, help="同版 Windows x64 正式 ZIP")
    parser.add_argument("--setup-url", help="为 --setup 指定直链，默认使用官网地址")
    parser.add_argument("--zip-url", help="为 --zip 指定直链，省略 --zip 时忽略")
    parser.add_argument("--key", required=True, type=Path, help="应用专用 Ed25519 原始 32 字节种子文件")
    parser.add_argument("--notes", default="")
    args = parser.parse_args()
    with (ROOT / "Cargo.toml").open("rb") as cargo:
        version = tomllib.load(cargo)["workspace"]["package"]["version"]
    parts = version.split(".")
    if len(parts) != 3 or any(not n.isdecimal() or int(n) > 65535 or str(int(n)) != n for n in parts):
        parser.error("稳定版须使用三段规范十进制版本")
    if args.key.stat().st_size != 32:
        parser.error("应用私钥须为原始 32 字节种子")
    key = Ed25519PrivateKey.from_private_bytes(args.key.read_bytes())
    public = (ROOT / "crates/island/update-key.hex").read_text("ascii").strip()
    if key.public_key().public_bytes_raw().hex() != public:
        parser.error("应用私钥与内置公钥不匹配")
    if args.sign_zip_manifest:
        path = args.sign_zip_manifest
        manifest = json.loads(path.read_bytes())
        if manifest["signer"] != "UNSIGNED" or "app_signature" in manifest:
            parser.error("只为尚未签名的 ZIP 发行清单签名")
        manifest["app_signature"] = key.sign(zip_message(manifest, version)).hex()
        path.write_bytes((json.dumps(manifest, indent=2) + "\n").encode())
        return
    setup = args.setup.resolve(strict=True)
    packages = {"windows-x64": (setup, "-setup.exe", args.setup_url)}
    if args.zip:
        packages["windows-x64-zip"] = (args.zip.resolve(strict=True), ".zip", args.zip_url)
    originals = {}
    for path, suffix, _ in packages.values():
        originals[path] = path.stat()
        if path.name != f"Island-{version}-windows-x64{suffix}" or not 0 < originals[path].st_size <= 128 << 20:
            parser.error("更新包名称、版本或大小不符")
    # 只读取 PE 资源；通过环境变量传递路径，不执行安装包或把路径拼入命令。
    versions = subprocess.check_output([
        "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
        "$v = [Diagnostics.FileVersionInfo]::GetVersionInfo($env:ISLAND_SETUP); "
        "$v.FileVersion; $v.ProductVersion",
    ], env={**os.environ, "ISLAND_SETUP": str(setup)}, text=True).splitlines()
    # Inno Setup 的版本资源有时会填充尾空格。
    if len(versions) != 2 or any(v.strip() not in (version, version + ".0") for v in versions):
        parser.error("安装包 FileVersion / ProductVersion 与 workspace 不符")
    timestamp = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    targets = {}
    for target, (path, _, link) in packages.items():
        original = originals[path]
        size = original.st_size
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        if target == "windows-x64-zip":
            try:
                check_zip(path, version, digest, key.public_key())
            except (KeyError, ValueError, TypeError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
                parser.error(f"ZIP 验证失败：{error}")
        current = path.stat()
        if (size, original.st_mtime_ns) != (current.st_size, current.st_mtime_ns):
            parser.error("检查期间更新包已变化")
        url = link or f"https://island.nodelane.net/releases/{version}/{path.name}"
        # 两个目标分别签名，安装版的签名原文与旧客户端保持一致。
        payload = ["app", 1, "stable", version, timestamp, args.notes, target, url, size, digest]
        message = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode()
        targets[target] = dict(url=url, size=size, sha256=digest, signature=key.sign(message).hex())
    latest = dict(version=version, published_at=timestamp, notes=args.notes, targets=targets)
    result = dict(schema=1, channel="stable", latest=latest)
    content = (json.dumps(result, ensure_ascii=False, indent=2) + "\n").encode()
    if len(content) > 64 << 10:
        parser.error("更新清单超出 64 KiB")
    output = setup.with_name("latest.json")
    output.write_bytes(content)
    print(output)


if __name__ == "__main__":
    main()

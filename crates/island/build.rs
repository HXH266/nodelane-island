use std::{env, error::Error, fs, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    let binary = env!("CARGO_PKG_NAME");
    let (dir, binaries): (_, &[_]) = if binary == "island" {
        (".", &[binary, "island-updater"])
    } else {
        ("../../island", &[binary])
    };
    println!("cargo::rerun-if-changed={dir}/island.rc");
    println!("cargo::rerun-if-changed={dir}/island.ico");
    if binary == "island" {
        // 缺少系统兼容性声明时，USER32 拒绝创建 WS_EX_LAYERED 编辑子窗口。
        let manifest = "../island-win/compat.manifest";
        println!("cargo::rerun-if-changed={manifest}");
        println!("cargo::rustc-link-arg-bin=island=/MANIFEST:EMBED");
        println!(
            "cargo::rustc-link-arg-bin=island=/MANIFESTINPUT:{}/{manifest}",
            env!("CARGO_MANIFEST_DIR")
        );
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?);
    // PE 固定版本的每段只有 16 位；字符串保留完整的 workspace 版本（含预发布标记）。
    let major = env!("CARGO_PKG_VERSION_MAJOR").parse::<u16>()?;
    let minor = env!("CARGO_PKG_VERSION_MINOR").parse::<u16>()?;
    let patch = env!("CARGO_PKG_VERSION_PATCH").parse::<u16>()?;
    let template = include_str!("island.rc")
        .replace("@NUMERIC_VERSION@", &format!("{major},{minor},{patch},0"))
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"));
    fs::write(out.join("island.ico"), include_bytes!("island.ico"))?;
    for name in binaries {
        fs::write(
            out.join(format!("{name}.rc")),
            template.replace("@BINARY@", name),
        )?;
        println!(
            "cargo::rustc-link-arg-bin={name}={}",
            out.join(format!("{name}.res")).display()
        );
    }

    // 普通终端没有开发者命令行的 PATH；SDK 也可能安装在非系统盘。
    let status = Command::new("powershell.exe")
        .current_dir(&out)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(
            r#"
            $ErrorActionPreference = 'Stop'
            $kits = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' KitsRoot10
            $rc = Get-Item (Join-Path $kits 'bin\*\x64\rc.exe') |
                Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
            foreach ($file in Get-ChildItem -Filter '*.rc') {
                & $rc.FullName /nologo $file.Name
                if ($LASTEXITCODE) { exit $LASTEXITCODE }
            }
            "#,
        )
        .status()?;
    if !status.success() {
        return Err(format!("Windows SDK rc.exe failed ({status})").into());
    }
    // MinGW 的链接器需要 COFF 对象，MSVC 可直接读取 Windows 资源。
    if binary == "island-preferences" && env::var("CARGO_CFG_TARGET_ENV")? == "gnu" {
        let resource = out.join(format!("{binary}.res"));
        let input = resource.with_extension("sdk.res");
        fs::rename(&resource, &input)?;
        let status = Command::new("windres")
            .args(["-J", "res", "-O", "coff", "-i"])
            .arg(input)
            .arg("-o")
            .arg(resource)
            .status()?;
        if !status.success() {
            return Err(format!("windres failed ({status})").into());
        }
    }
    Ok(())
}

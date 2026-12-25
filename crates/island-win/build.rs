use std::{env, error::Error, fs, path::PathBuf, slice};
use windows::{
    Win32::Graphics::Direct3D::{
        Fxc::{
            D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
            D3DCOMPILE_WARNINGS_ARE_ERRORS, D3DCompile,
        },
        ID3DBlob,
    },
    core::s,
};

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: D3DCompile owns this contiguous buffer for the lifetime of the borrowed blob.
    unsafe { slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn main() -> Result<(), Box<dyn Error>> {
    // 分层子窗口要求进程声明系统兼容性，桌面联测与宿主使用同一份清单。
    println!("cargo::rerun-if-changed=compat.manifest");
    println!("cargo::rustc-link-arg=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg=/MANIFESTINPUT:{}/compat.manifest",
        env!("CARGO_MANIFEST_DIR")
    );
    println!("cargo::rerun-if-changed=../../sdk/hlsl/island.hlsl");
    let source = include_bytes!("../../sdk/hlsl/island.hlsl");
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo OUT_DIR")?);
    for (entry, profile, filename) in [
        (s!("vertex"), s!("vs_5_0"), "blob.vs.cso"),
        (s!("pixel"), s!("ps_5_0"), "blob.ps.cso"),
    ] {
        let (mut code, mut diagnostics) = (None, None);
        // SAFETY: The source slice, NUL-terminated names and both output slots live through the call.
        let result = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                s!("island.hlsl"),
                None,
                None,
                entry,
                profile,
                D3DCOMPILE_ENABLE_STRICTNESS
                    | D3DCOMPILE_OPTIMIZATION_LEVEL3
                    | D3DCOMPILE_WARNINGS_ARE_ERRORS,
                0,
                &mut code,
                Some(&mut diagnostics),
            )
        };
        if let Some(message) = diagnostics {
            eprintln!(
                "{}",
                String::from_utf8_lossy(bytes(&message)).trim_end_matches('\0')
            );
        }
        result?;
        fs::write(
            output.join(filename),
            bytes(&code.ok_or("D3DCompile returned no bytecode")?),
        )?;
    }
    Ok(())
}

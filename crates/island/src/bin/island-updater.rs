#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

#[path = "island-updater/transaction.rs"]
mod transaction;

use anyhow::{Context, Result, bail, ensure};
use island::upgrade::{Kind, MAX_INDEX, PUBLIC_KEY, folder, host_dir, verified_file, zip::*};
use island_core::prefs::window::AppUpdate;
use island_script::package;
use island_win::named_objects::{UpdateHost, create_named_mutex};
use std::{env, path::Path, process::Command};

fn main() -> Result<()> {
    let [id, restart, digest]: [String; 3] = env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| anyhow::anyhow!("请从 NodeLane Island 发起更新"))?;
    ensure!(matches!(restart.as_str(), "0" | "1"), "无效的重启参数");
    let host = UpdateHost::open(&id)?;
    let exe = host.executable.clone();
    let app = host_dir(&exe)?;
    let guard = create_named_mutex(MUTEX)?.context("已有更新在进行")?;
    // 只处理实际发起握手的宿主，命令行不接受目录或下载地址。
    let result = apply(app, &id, &digest, host);
    drop(guard);
    result.inspect_err(|error| {
        island_win::preferences::warning("NodeLane Island · 更新未完成", &format!("{error:#}"));
    })?;
    if restart == "1" {
        Command::new(&exe)
            .current_dir(app)
            .spawn()
            .inspect_err(|error| {
                island_win::preferences::warning(
                    "NodeLane Island · 请手动重启",
                    &error.to_string(),
                );
            })?;
    }
    Ok(())
}

fn apply(app: &Path, id: &str, digest: &str, host: UpdateHost) -> Result<()> {
    let _root = lock_app(app, true)?;
    if digest == "recover" {
        host.wait_for_exit()?;
        return transaction::recover(app, id);
    }
    let (updates, _locks) = folder(false)?;
    let runner = updates.join("zip-runner");
    let _runner = package::lock_directory(&runner, false)?;
    let index = read(&runner.join("latest.json"), MAX_INDEX)?;
    let (AppUpdate::Available(installer, ..), _) =
        Kind::Zip.parse(&index, env!("CARGO_PKG_VERSION"), PUBLIC_KEY)?
    else {
        bail!("未找到适用的 ZIP 更新");
    };
    ensure!(installer.sha256 == digest, "更新版本已变化");
    let path = updates.join(Kind::Zip.filename(&installer.version));
    let (_file, bytes) = verified_file(&path, &installer)?;
    let files = package::read_distribution(&bytes)?;
    drop(bytes);
    transaction::install(app, id, &installer.version, files, || {
        Ok(host.wait_for_exit()?)
    })
}

use crate::native::Apartment;
use island_core::{activity::ChannelId, stage::WindowMode};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
                FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
            },
        },
    },
    core::{HRESULT, Result, w},
};

#[derive(Clone)]
pub enum Pick {
    Package,
    Application(WindowMode),
    Sound(Option<ChannelId>),
}

pub async fn pick_files(kind: Pick) -> std::result::Result<Vec<PathBuf>, String> {
    // GPUI 的通用路径选择器没有扩展名过滤；独立 STA 只返回路径。
    // SAFETY: 仅取当前 UI 线程的活动窗口作为系统对话框所有者。
    let owner = unsafe { GetActiveWindow() }.0 as isize;
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("Island file picker".into())
        .spawn(move || {
            let result =
                choose(HWND(owner as _), kind).map_err(|err| format!("无法选择文件：{err}"));
            let _ = tx.try_send(result);
        })
        .map_err(|err| err.to_string())?;
    rx.recv().await.map_err(|_| "文件选择器已退出".to_owned())?
}

fn choose(owner: HWND, kind: Pick) -> Result<Vec<PathBuf>> {
    let _sta = Apartment::init()?;
    // SAFETY: COM 对象和过滤器在同一 STA 使用；复制系统返回的路径后释放任务内存。
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM;
        let (name, spec) = match kind {
            Pick::Package => {
                options |= FOS_ALLOWMULTISELECT;
                (w!("NodeLane Island 插件包 (*.island)"), w!("*.island"))
            }
            Pick::Application(_) => (w!("应用程序 (*.exe)"), w!("*.exe")),
            Pick::Sound(_) => (w!("提醒音 · 16 位 PCM WAV (*.wav)"), w!("*.wav")),
        };
        dialog.SetOptions(options)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: name,
            pszSpec: spec,
        }])?;
        if let Err(err) = dialog.Show(Some(owner)) {
            return if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                Ok(Vec::new())
            } else {
                Err(err)
            };
        }
        let files = dialog.GetResults()?;
        (0..files.GetCount()?)
            .map(|i| {
                let raw = files.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = OsString::from_wide(raw.as_wide());
                CoTaskMemFree(Some(raw.0.cast()));
                Ok(path.into())
            })
            .collect()
    }
}

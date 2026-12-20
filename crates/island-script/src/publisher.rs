//! 作者 CLI 的 Windows 控制台与系统随机数入口。

use std::io::{self, Write};
use windows::Win32::{
    Foundation::HANDLE,
    Security::{
        Credentials::CRED_MAX_CREDENTIAL_BLOB_SIZE,
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    },
    System::Console::{
        CONSOLE_MODE, CONSOLE_READCONSOLE_CONTROL, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
        ENABLE_PROCESSED_INPUT, GetConsoleMode, GetStdHandle, ReadConsoleW, STD_INPUT_HANDLE,
        SetConsoleMode,
    },
};

pub fn random_seed() -> windows::core::Result<[u8; 32]> {
    let mut seed = [0; 32];
    // SAFETY: 使用系统首选随机数生成器，无需算法句柄；定长输出在调用期间独占。
    unsafe { BCryptGenRandom(None, &mut seed, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? };
    Ok(seed)
}

pub fn read_api_key(label: &str) -> io::Result<String> {
    let mut mode = CONSOLE_MODE::default();
    // 禁用回显后才提示输入；重定向时 GetConsoleMode 失败，绝不退回明文输入。
    // SAFETY: 标准输入句柄由进程持有，模式输出指针在调用期间有效。
    let input = unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE)?;
        GetConsoleMode(input, &mut mode)?;
        SetConsoleMode(
            input,
            (mode | ENABLE_LINE_INPUT) & !(ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT),
        )?;
        input
    };
    let result = prompt(input, label);
    // SAFETY: 无论读取成功、取消还是出错，均先用同一句柄恢复原模式。
    unsafe { SetConsoleMode(input, mode)? };
    writeln!(io::stderr())?;
    result
}

fn prompt(input: HANDLE, label: &str) -> io::Result<String> {
    write!(io::stderr(), "{label}（输入不回显）：")?;
    // 让 Ctrl+C 唤醒读取而非直接终止进程，确保控制台模式可恢复。
    let mut control = CONSOLE_READCONSOLE_CONTROL {
        nLength: size_of::<CONSOLE_READCONSOLE_CONTROL>() as u32,
        dwCtrlWakeupMask: 1 << 3,
        ..Default::default()
    };
    let mut line = [0u16; CRED_MAX_CREDENTIAL_BLOB_SIZE as usize + 2];
    let mut count = 0;
    // SAFETY: 缓冲长度以 UTF-16 码元计，读取数和控制结构在同步调用期间均可写。
    unsafe {
        ReadConsoleW(
            input,
            line.as_mut_ptr().cast(),
            line.len() as u32,
            &mut count,
            Some(&raw mut control),
        )?;
    }
    let line = &line[..count as usize];
    let key = line
        .strip_suffix(&[13, 10])
        .or_else(|| line.strip_suffix(&[13]))
        .ok_or(io::ErrorKind::InvalidInput)?;
    String::from_utf16(key).map_err(|_| io::ErrorKind::InvalidData.into())
}

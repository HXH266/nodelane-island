use anyhow::{Context, Result, bail};
use island::feed::{self, Portal};
use island_script::package;
use std::{ffi::OsString, path::PathBuf};

pub const HELP: &str = "\
NodeLane Island 插件发布工具

  island-cli login [--portal URL | --source URL]
  island-cli logout [--portal URL | --source URL]
  island-cli screenshot PNG 说明 [--output FILE] [--portal URL]
  island-cli pack [PATH] [--key FILE] [--output FILE]
  island-cli verify FILE
  island-cli submit PATH [--source-zip FILE] [--key FILE] [--portal URL]
  island-cli status [--portal URL]
  island-cli publish [PATH] --source URL [--key FILE]
  island-cli unlist ID VERSION --source URL

login    无回显输入投稿令牌，按平台保存到 Windows 凭据管理器。指定 --source 时输入源的 API 密钥。
logout   清除本机对应凭据，保留签名身份。
screenshot 上传公开 PNG，输出 screenshots.json；--output 新建 UTF-8 清单。
pack     签名并打包，默认在当前目录生成 <id>-<version>.island。
verify   离线校验 .island 签名、内容和兼容性，输出 <id>-<version>.island。
submit   打包提交审核，或原样提交现成 .island。审核通过后由平台上架。
status   查看本人的提审记录及退回原因。
publish  打包发布并回读确认；现成 .island 原样上传，不接受 --key。
unlist   在指定源下架一个版本。

PATH     单个 .lua 文件或含 init.lua 的目录，省略时使用当前目录。
--portal 开发者平台根地址，默认 https://island-dev.nodelane.net。
--source NuGet V3 服务索引 URL（HTTPS，回环地址可用 HTTP）。
--source-zip 附加审核源码 ZIP，放在插件目录外，不随原包上架。两者合计不超过 64 MiB。
--key    从文件只读载入 32 字节 Ed25519 原始种子。省略时首次签名自动生成，
         保存在 Windows 凭据管理器，跨源复用。";

pub enum Target {
    Source(String),
    Portal(Portal),
}

impl Target {
    pub fn url(&self) -> &str {
        match self {
            Self::Source(index) => index,
            Self::Portal(portal) => portal.origin(),
        }
    }
}

pub enum Command {
    Help,
    Verify(PathBuf),
    Login(Target),
    Logout(Target),
    Screenshot {
        input: PathBuf,
        alt: String,
        output: Option<PathBuf>,
        portal: Portal,
    },
    Submit {
        input: PathBuf,
        source_zip: Option<PathBuf>,
        key: Option<PathBuf>,
        portal: Portal,
    },
    Status(Portal),
    Pack {
        input: PathBuf,
        key: Option<PathBuf>,
        output: Option<PathBuf>,
    },
    Publish {
        input: PathBuf,
        key: Option<PathBuf>,
        source: String,
    },
    Unlist {
        id: String,
        version: String,
        source: String,
    },
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Command> {
    let Some(verb) = args.next() else {
        return Ok(Command::Help);
    };
    let verb = verb.to_str().context("命令无效")?;
    match verb {
        "help" | "-h" | "--help" => return Ok(Command::Help),
        "login" | "logout" | "screenshot" | "submit" | "status" | "pack" | "verify" | "publish"
        | "unlist" => {}
        _ => bail!("未知命令，请运行 island-cli --help"),
    }
    let (mut source, mut portal, mut key, mut output) = (None, None, None, None);
    let mut source_zip = None;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                .context("选项缺少参数")
        };
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("--source")
                if matches!(verb, "login" | "logout" | "publish" | "unlist")
                    && source.is_none()
                    && portal.is_none() =>
            {
                let url = value()?;
                source = Some(feed::normalize(url.to_str().context("源地址无效")?)?);
            }
            Some("--portal")
                if matches!(
                    verb,
                    "login" | "logout" | "screenshot" | "submit" | "status"
                ) && portal.is_none()
                    && source.is_none() =>
            {
                portal = Some(Portal::new(value()?.to_str().context("平台地址无效")?)?);
            }
            Some("--key") if matches!(verb, "pack" | "publish" | "submit") && key.is_none() => {
                key = Some(PathBuf::from(value()?));
            }
            Some("--source-zip") if verb == "submit" && source_zip.is_none() => {
                source_zip = Some(PathBuf::from(value()?));
            }
            Some("--output") if matches!(verb, "pack" | "screenshot") && output.is_none() => {
                output = Some(PathBuf::from(value()?));
            }
            // 不回显用户传入的未知选项或其值，避免误把密钥写进日志。
            _ if arg.is_empty() || arg.as_encoded_bytes().starts_with(b"-") => {
                bail!("选项无效或重复，请运行 island-cli --help")
            }
            _ => positional.push(arg),
        }
    }

    let portal = || portal.map_or_else(|| Portal::new("https://island-dev.nodelane.net"), Ok);
    let missing_source = "请用 --source URL 指定插件源";
    match verb {
        "login" | "logout" if positional.is_empty() => {
            let target = match source {
                Some(url) => Target::Source(url),
                None => Target::Portal(portal()?),
            };
            Ok(if verb == "login" {
                Command::Login(target)
            } else {
                Command::Logout(target)
            })
        }
        "status" if positional.is_empty() => Ok(Command::Status(portal()?)),
        "screenshot" if positional.len() == 2 => Ok(Command::Screenshot {
            input: PathBuf::from(&positional[0]),
            alt: positional[1].to_str().context("截图说明无效")?.to_owned(),
            output,
            portal: portal()?,
        }),
        "submit" if positional.len() == 1 => Ok(Command::Submit {
            input: PathBuf::from(&positional[0]),
            source_zip,
            key,
            portal: portal()?,
        }),
        "verify" if positional.len() == 1 => Ok(Command::Verify(PathBuf::from(&positional[0]))),
        "unlist" if positional.len() == 2 => {
            let id = positional[0].to_str().context("ID 无效")?;
            let version = positional[1].to_str().context("版本无效")?;
            // NuGet 的 ID 范围更宽，下架前按插件发布契约校验。
            package::validate_id(id)?;
            package::version(version)?;
            Ok(Command::Unlist {
                id: id.to_owned(),
                version: version.to_owned(),
                source: source.context(missing_source)?,
            })
        }
        "pack" | "publish" if positional.len() <= 1 => {
            let input = positional
                .pop()
                .map(PathBuf::from)
                .unwrap_or_else(|| ".".into());
            if verb == "pack" {
                Ok(Command::Pack { input, key, output })
            } else {
                Ok(Command::Publish {
                    input,
                    key,
                    source: source.context(missing_source)?,
                })
            }
        }
        _ => bail!("参数数量有误，请运行 island-cli --help"),
    }
}

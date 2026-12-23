//! Background-thread persistence for host preferences, Channel policy and non-secret Settings.

mod draft;
mod edit;
mod worker;
pub use worker::{ConfigWriter, LiveSettings, TransactionError};

use anyhow::{Context, Result, ensure};
use island_script::same_toml as same;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use toml::{Table, Value};
use toml_edit::ImDocument;

/// Each component is a literal TOML key, including names containing dots or quotes.
#[derive(Clone, Debug)]
pub struct ConfigEdit {
    keys: Vec<String>,
    value: Option<Value>,
}

impl ConfigEdit {
    /// An unknown default (e.g. Priority before the first self-report) keeps any explicit
    /// value as an override. Passing no value always resets the key.
    pub fn new(keys: &[&str], default: Option<&Value>, value: Option<&Value>) -> Self {
        Self {
            keys: keys.iter().map(|s| (*s).to_owned()).collect(),
            value: value
                .filter(|v| default.is_none_or(|d| !same(v, d)))
                .cloned(),
        }
    }

    pub fn setting(plugin: &str, key: &str, default: &Value, value: Option<&Value>) -> Self {
        Self {
            keys: ["plugins", plugin, "settings", key]
                .map(str::to_owned)
                .into(),
            value: value.and_then(|value| setting_override(value, Some(default))),
        }
    }

    fn setting_key(&self) -> Option<(&str, &str)> {
        match self.keys.as_slice() {
            [root, id, section, key, ..] if root == "plugins" && section == "settings" => {
                Some((id, key))
            }
            _ => None,
        }
    }
}

// Discovery merges tables recursively and replaces arrays as units. Saving the effective
// table must not pin inherited siblings when a later Header changes their defaults.
fn setting_override(value: &Value, default: Option<&Value>) -> Option<Value> {
    match (value, default) {
        (Value::Table(values), Some(Value::Table(defaults))) => {
            let overrides: Table = values
                .iter()
                .filter_map(|(key, value)| {
                    setting_override(value, defaults.get(key)).map(|v| (key.clone(), v))
                })
                .collect();
            (!overrides.is_empty()).then_some(Value::Table(overrides))
        }
        (value, Some(default)) if same(value, default) => None,
        (value, _) => Some(value.clone()),
    }
}

/// Downcast a write or query error to obtain the one-based source line for diagnostics.
#[derive(Debug)]
pub struct SyntaxError {
    pub line: usize,
    path: PathBuf,
    message: String,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}（第 {} 行）：{}",
            self.path.display(),
            self.line,
            self.message
        )
    }
}

impl std::error::Error for SyntaxError {}

impl SyntaxError {
    fn at(path: &Path, bytes: &[u8], offset: usize, message: String) -> Self {
        Self {
            line: 1 + bytes[..offset].iter().filter(|&&b| b == b'\n').count(),
            path: path.to_owned(),
            message,
        }
    }
}

fn utf8<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str> {
    Ok(str::from_utf8(bytes)
        .map_err(|e| SyntaxError::at(path, bytes, e.valid_up_to(), e.to_string()))?)
}

fn parse<'a>(path: &Path, source: &'a str) -> Result<ImDocument<&'a str>> {
    Ok(ImDocument::parse(source).map_err(|error| {
        let offset = error.span().map_or(0, |span| span.start);
        SyntaxError::at(path, source.as_bytes(), offset, error.message().to_owned())
    })?)
}

fn apply(table: &mut Table, keys: &[String], value: Option<&Value>) -> Result<bool> {
    let (key, rest) = keys.split_first().context("empty configuration path")?;
    if rest.is_empty() {
        return Ok(match value {
            Some(value) if table.get(key).is_some_and(|v| same(v, value)) => false,
            Some(value) => {
                table.insert(key.clone(), value.clone());
                true
            }
            None => table.remove(key).is_some(),
        });
    }
    if value.is_none() && !table.contains_key(key) {
        return Ok(false);
    }
    let child = table
        .entry(key)
        .or_insert_with(|| Value::Table(Table::new()));
    let child = child
        .as_table_mut()
        .with_context(|| format!("{key:?} must be a TOML table"))?;
    let changed = apply(child, rest, value)?;
    if changed && child.is_empty() {
        table.remove(key);
    }
    Ok(changed)
}

fn settings<'a>(table: &'a Table, plugin: &str) -> Result<Option<&'a Table>> {
    let mut table = table;
    for key in ["plugins", plugin, "settings"] {
        let Some(item) = table.get(key) else {
            return Ok(None);
        };
        table = item
            .as_table()
            .with_context(|| format!("{key:?} must be a TOML table"))?;
    }
    Ok(Some(table))
}

/// Immediate, atomic write. Returns true only when the file was replaced.
#[cfg(test)]
fn write_setting(
    path: &Path,
    plugin: &str,
    key: &str,
    default: &Value,
    value: Option<&Value>,
) -> Result<bool> {
    write_config(path, &[ConfigEdit::setting(plugin, key, default, value)])
}

/// Apply related overrides in one replacement, e.g. several Priority or Channel changes.
#[cfg(test)]
fn write_config(path: &Path, edits: &[ConfigEdit]) -> Result<bool> {
    update_config(path, |table| apply_batch(table, edits).map(drop))
}

// 从完整配置找引用，停用、已卸载插件保留的渠道也要一起复原。
pub(super) fn local_sound_refs(file: &Table, mut visit: impl FnMut(&[&str], &str, &str)) {
    let mut check = |keys: &[&str], value: Option<&Value>| {
        if let Some((hash, name)) = value
            .and_then(Value::as_str)
            .and_then(island_core::prefs::local_sound)
        {
            visit(keys, hash, name);
        }
    };
    check(
        &["alert_sound", "default"],
        file.get("alert_sound").and_then(|v| v.get("default")),
    );
    let Some(plugins) = file.get("plugins").and_then(Value::as_table) else {
        return;
    };
    for (id, plugin) in plugins {
        let Some(channels) = plugin.get("channels").and_then(Value::as_table) else {
            continue;
        };
        for (channel, prefs) in channels {
            check(
                &["plugins", id, "channels", channel, "sound"],
                prefs.get("sound"),
            );
        }
    }
}

fn reset_sound(path: &Path, hash: &str) -> Result<()> {
    update_config(path, |file| {
        // 外部编辑触发重试时重新找引用，不能复原已改选其他声音的渠道。
        let mut edits = vec![ConfigEdit::new(&["alert_sound", "local", hash], None, None)];
        local_sound_refs(file, |keys, used, _| {
            if used.eq_ignore_ascii_case(hash) {
                edits.push(ConfigEdit::new(keys, None, None));
            }
        });
        apply_batch(file, &edits).map(drop)
    })
    .map(drop)
}

type Validate<'a> = dyn Fn(&str, &Table, &[&str]) -> Result<Table> + 'a;
type Touched = BTreeMap<String, BTreeSet<String>>;

/// Apply every key before checking any related Settings. A whole plugin or plugins-table edit
/// can also reset Settings, including those of a plugin removed by the edit.
fn apply_batch(table: &mut Table, edits: &[ConfigEdit]) -> Result<(bool, Touched)> {
    let mut changed = false;
    let mut touched = Touched::new();
    for edit in edits {
        let mut containers = BTreeSet::new();
        match edit.keys.as_slice() {
            [root] if root == "plugins" => {
                for entry in [table.get(root), edit.value.as_ref()].into_iter().flatten() {
                    containers.extend(
                        entry
                            .as_table()
                            .context("plugins must be a TOML table")?
                            .keys()
                            .cloned(),
                    );
                }
            }
            [root, id] if root == "plugins" => {
                containers.insert(id.to_owned());
            }
            [root, id, section] if root == "plugins" && section == "settings" => {
                containers.insert(id.to_owned());
            }
            _ => {
                if let Some((id, key)) = edit.setting_key() {
                    touched.entry(id.into()).or_default().insert(key.into());
                }
            }
        }
        let before = containers
            .into_iter()
            .map(|id| {
                let old = settings(table, &id)?.cloned().unwrap_or_default();
                Ok((id, old))
            })
            .collect::<Result<Vec<_>>>()?;
        changed |= apply(table, &edit.keys, edit.value.as_ref())?;
        for (id, old) in before {
            let empty = Table::new();
            let new = settings(table, &id)?.unwrap_or(&empty);
            let keys = touched.entry(id).or_default();
            keys.extend(
                old.keys()
                    .chain(new.keys())
                    .filter(|k| {
                        !old.get(*k)
                            .zip(new.get(*k))
                            .is_some_and(|(a, b)| same(a, b))
                    })
                    .cloned(),
            );
        }
    }
    Ok((changed, touched))
}

fn effective_settings(
    id: &str,
    overrides: &Table,
    keys: &BTreeSet<String>,
    validate: &Validate<'_>,
) -> Result<Table> {
    let keys: Vec<_> = keys.iter().map(String::as_str).collect();
    let merged =
        validate(id, overrides, &keys).with_context(|| format!("validating Settings for {id}"))?;
    for key in keys {
        ensure!(merged.contains_key(key), "unknown Setting {key:?} for {id}");
    }
    Ok(merged)
}

static CONFIG_WRITERS: Mutex<()> = Mutex::new(());

fn update_config(path: &Path, mut update: impl FnMut(&mut Table) -> Result<()>) -> Result<bool> {
    let _guard = CONFIG_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    update_file(path, |bytes| render_config(path, bytes, &mut update))
}

fn render_config(
    path: &Path,
    bytes: &[u8],
    update: impl FnOnce(&mut Table) -> Result<()>,
) -> Result<Option<String>> {
    let source = utf8(path, bytes)?;
    // UTF-8 BOM 不计入解析器偏移，内存重扫与最终写盘使用同一份保注释差分。
    let body = source.strip_prefix('\u{feff}').unwrap_or(source);
    let doc = parse(path, body)?;
    let before = values(doc.clone())?;
    let mut after = before.clone();
    update(&mut after)?;
    let Some(mut text) = edit::render(&doc, &before, &after)? else {
        return Ok(None);
    };
    if body.len() != source.len() {
        text.insert(0, '\u{feff}');
    }
    Ok(Some(text))
}

fn values(doc: ImDocument<&str>) -> Result<Table> {
    use serde::Deserialize;
    Ok(Table::deserialize(toml_edit::de::Deserializer::from(doc))?)
}

pub(super) fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        result => Ok(Some(
            result.with_context(|| format!("reading {}", path.display()))?,
        )),
    }
}

/// The caller serializes its own writers. Recheck the disk version after syncing the
/// temporary file and before publishing it.
pub(super) fn update_file(
    path: &Path,
    mut update: impl FnMut(&[u8]) -> Result<Option<String>>,
) -> Result<bool> {
    // Rebase on an intervening save. A continuously changing file stays write-protected.
    for _ in 0..2 {
        let original = read_file(path)?;
        let next = update(original.as_deref().unwrap_or_default())?;
        match next.filter(|text| original.as_deref() != Some(text.as_bytes())) {
            Some(text) if replace_if_current(path, original.as_deref(), text.as_bytes())? => {
                return Ok(true);
            }
            // Even a no-op consumes pending edits. An editor may have saved a conflicting
            // value or invalid syntax while the worker was checking the latest Header.
            None if read_file(path)? == original => return Ok(false),
            _ => {}
        }
    }
    anyhow::bail!("{} changed during write", path.display())
}

fn replace_if_current(path: &Path, original: Option<&[u8]>, bytes: &[u8]) -> Result<bool> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(path.parent().context("missing configuration directory")?)?;
    let (temporary, mut file) = loop {
        let id = SERIAL.fetch_add(1, Ordering::Relaxed);
        // 与 WatchSet 约定专用临时名，写入失败时创建、删除临时文件不能触发下一次重试。
        let candidate =
            path.with_file_name(format!(".island-write-{}-{id}.tmp", std::process::id()));
        match File::create_new(&candidate) {
            Ok(file) => break (candidate, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };
    let publish = (|| -> Result<bool> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if read_file(path)?.as_deref() != original {
            return Ok(false);
        }
        fs::rename(&temporary, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(true)
    })();
    if !matches!(publish, Ok(true)) {
        let _ = fs::remove_file(&temporary);
    }
    publish
}

#[cfg(test)]
mod tests;

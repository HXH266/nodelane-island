use super::{Config, DiscoveryError, PluginSpec, RejectedEntry, duplicate, header, read_source};
use crate::{
    Credentials,
    managed::{self, Release},
};
use std::{collections::BTreeMap, io, path::Path};

pub(super) fn scan(
    root: &Path,
    config_path: &Path,
    config: &Config,
    plugins: &mut BTreeMap<String, PluginSpec>,
    rejected: &mut Vec<RejectedEntry>,
) -> Result<(), DiscoveryError> {
    for record in
        managed::scan(root).map_err(|e| DiscoveryError::at(&managed::index_path(root), e))?
    {
        let Some((release, source)) = record.current_entry(root) else {
            continue;
        };
        // 入口由安装记录独占，读取失败也不能让同 ID 的开发源码接管。
        if let Some(local) = plugins.remove(&record.id) {
            rejected.push(duplicate(local, &source));
        }
        let mut spec = match entry(release, &source) {
            Ok(spec) => spec,
            Err(error) => {
                rejected.push(error);
                continue;
            }
        };
        if let Err(error) = config.apply(&mut spec, config_path) {
            let mut diagnostic = RejectedEntry::new(config_path, error);
            diagnostic.retain = Some(source);
            rejected.push(diagnostic);
            continue;
        }
        plugins.insert(record.id, spec);
    }
    Ok(())
}

fn entry(release: &Release, source: &Path) -> Result<PluginSpec, RejectedEntry> {
    let invalid = |error: io::Error| RejectedEntry::new(source, error.into());
    managed::plain(source).map_err(invalid)?;
    let script = read_source(source).map_err(invalid)?;
    let origin = Credentials::managed_origin(&release.key).map_err(invalid)?;
    let spec = header::parse(source, Some(origin), script.into(), true)
        .map_err(|error| RejectedEntry::new(source, error))?;
    if spec.id != release.id || spec.version != release.version {
        return Err(invalid(io::Error::other("插件入口与安装记录不符")));
    }
    Ok(spec)
}

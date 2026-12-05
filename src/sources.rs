use crate::{Failure, Result, projects};
use alloc::collections::BTreeSet;
use cargo_config2::Config;
use core::fmt;
use error_stack::{Report, ResultExt as _};
use reqwest::Url;
use std::path::{Path, PathBuf};
use toml_edit::Item;
const CRATES_IO: &str = "crates-io";
const CRATES_IO_SPARSE: &str = "sparse+https://index.crates.io/";
const CRATES_IO_GIT: &str = "https://github.com/rust-lang/crates.io-index";
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Package {
    pub name: String,
    pub source: Source,
}
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Source {
    Sparse(Url),
    OtherRegistry(String),
    Git(String),
    Path(PathBuf),
}
impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Match ergonomics borrow the non-Copy source values"
        )]
        match self {
            Self::Sparse(url) => url.fmt(f),
            Self::OtherRegistry(source) | Self::Git(source) => f.write_str(source),
            Self::Path(path) => path.display().fmt(f),
        }
    }
}
impl Package {
    pub fn new(key: &str, item: &Item, folder: &Path, config: &Config) -> Result<Self> {
        let name = field(item, "package").unwrap_or(key);
        let source = if let Some(url) = field(item, "git") {
            Source::Git(url.to_owned())
        } else if let Some(path) = field(item, "path") {
            Source::Path(projects::canonical(&folder.join(path))?)
        } else {
            registry(config, field(item, "registry").unwrap_or(CRATES_IO))?
        };
        let actual_name = match source {
            Source::Sparse(_) | Source::OtherRegistry(_) => name.to_ascii_lowercase(),
            Source::Git(_) | Source::Path(_) => name.to_owned(),
        };
        Ok(Self {
            name: actual_name,
            source,
        })
    }
}
fn field<'item>(item: &'item Item, name: &str) -> Option<&'item str> {
    item.get(name)?.as_str()
}
fn registry(config: &Config, initial: &str) -> Result<Source> {
    let mut visited = BTreeSet::new();
    let mut name = initial;
    loop {
        if !visited.insert(name) {
            return Err(Report::new(Failure("cyclic Cargo source replacement"))
                .attach(format!("registry {initial:?}, repeated source {name:?}")));
        }
        let source = config.source.get(name);
        if let Some(replacement) = source.and_then(|entry| entry.replace_with.as_deref()) {
            name = replacement;
            continue;
        }
        if let Some(local) = source.and_then(|entry| {
            entry
                .local_registry
                .as_deref()
                .or(entry.directory.as_deref())
        }) {
            return Ok(Source::OtherRegistry(local.display().to_string()));
        }
        if let Some(git) = source.and_then(|entry| entry.git.as_deref()) {
            return Ok(Source::OtherRegistry(git.to_owned()));
        }
        let url = source
            .and_then(|entry| entry.registry.as_deref())
            .or_else(|| {
                let entry = config.registries.get(name)?;
                entry.index.as_deref()
            });
        return match url {
            Some(index) => index_source(index),
            None if name == CRATES_IO => index_source(CRATES_IO_SPARSE),
            None => {
                Err(Report::new(Failure("Cargo registry has no index URL")).attach(name.to_owned()))
            }
        };
    }
}
fn index_source(index: &str) -> Result<Source> {
    let address = if index.trim_end_matches('/').trim_end_matches(".git") == CRATES_IO_GIT {
        CRATES_IO_SPARSE
    } else {
        index
    };
    let Some(http_url) = address.strip_prefix("sparse+") else {
        return Ok(Source::OtherRegistry(address.to_owned()));
    };
    let mut url = Url::parse(http_url)
        .change_context(Failure("invalid sparse index URL"))
        .attach_with(|| http_url.to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Ok(Source::OtherRegistry(address.to_owned()));
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(Source::Sparse(url))
}

use crate::{
    Failure, Result,
    sources::Package,
    versions::{self, Release},
};
use alloc::collections::BTreeMap;
use error_stack::ResultExt as _;
use rayon::prelude::{IntoParallelRefIterator as _, ParallelIterator as _};
use reqwest::{Url, blocking::Client};
use semver::Version;
use tame_index::{IndexKrate, KrateName};
pub(super) fn fetch<'packages>(
    requests: &[(&'packages Package, &Url)],
) -> Result<BTreeMap<&'packages Package, Vec<Release>>> {
    if requests.is_empty() {
        return Ok(BTreeMap::new());
    }
    let client = Client::builder()
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .change_context(Failure("could not start sparse index HTTP client"))?;
    requests
        .par_iter()
        .map(|&(package, url)| {
            let releases = lookup(&client, url, &package.name)
                .attach_with(|| format!("{} ({url})", package.name))?;
            Ok((package, releases))
        })
        .collect()
}
fn lookup(client: &Client, base: &Url, name: &str) -> Result<Vec<Release>> {
    let krate = KrateName::try_from(name).change_context(Failure("invalid crate name"))?;
    let url = base
        .join(&krate.relative_path(Some('/')))
        .change_context(Failure("could not build crate index URL"))?;
    let response = client
        .get(url)
        .send()
        .change_context(Failure("could not fetch sparse index entry"))?;
    let data = response
        .error_for_status()
        .change_context(Failure("sparse index returned an HTTP error"))?
        .bytes()
        .change_context(Failure("could not read sparse index response"))?;
    let entry = IndexKrate::from_slice(&data)
        .change_context(Failure("could not parse sparse index entry"))?;
    let mut releases = Vec::new();
    for published in entry.versions.iter().filter(|version| !version.is_yanked()) {
        let version = Version::parse(&published.version)
            .change_context(Failure("invalid published version in index"))
            .attach_with(|| published.version.to_string())?;
        if version.pre.is_empty() {
            let msrv = published
                .rust_version
                .as_deref()
                .map(versions::rust_version)
                .transpose()?;
            releases.push(Release { version, msrv });
        }
    }
    releases.sort_unstable_by(|left, right| right.version.cmp_precedence(&left.version));
    if releases.is_empty() {
        eprintln!("warning: {name} ({base}) has no stable, non-yanked releases");
    }
    Ok(releases)
}

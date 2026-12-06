use crate::manifest::Requirement;
use cargo::workspace::Summary;
use core::cmp::Ordering;
use semver::{BuildMetadata, Comparator, Op, Version, VersionReq};
pub(crate) struct Release {
    pub version: Version,
    pub msrv: Option<Version>,
}
const fn comparator(requirement: &VersionReq) -> Option<&Comparator> {
    let comparators = requirement.comparators.as_slice();
    if comparators.len() != 1 {
        return None;
    }
    let Some(entry) = comparators.first() else {
        return None;
    };
    if matches!(entry.op, Op::Caret | Op::Tilde | Op::Exact) {
        Some(entry)
    } else {
        None
    }
}
pub(crate) fn newest<'releases>(
    requirement: &VersionReq,
    releases: &'releases [Release],
    msrv: Option<&Version>,
    incompatible: bool,
) -> Option<&'releases Release> {
    releases.iter().find(|release| {
        (incompatible || requirement.matches(&release.version))
            && msrv
                .zip(release.msrv.as_ref())
                .is_none_or(|(required, package)| package <= required)
    })
}
pub(crate) fn upgrade(requirement: &Requirement, version: &Version) -> Option<String> {
    let current = comparator(&requirement.parsed)?;
    let lower_bound = Version {
        major: current.major,
        minor: current.minor.unwrap_or_default(),
        patch: current.patch.unwrap_or_default(),
        pre: current.pre.clone(),
        build: BuildMetadata::EMPTY,
    };
    if version.cmp_precedence(&lower_bound) != Ordering::Greater {
        return None;
    }
    let prefix = if current.op == Op::Tilde {
        "~"
    } else if current.op == Op::Exact {
        "="
    } else if requirement.text.trim_start().starts_with('^') {
        "^"
    } else {
        ""
    };
    Some(format!(
        "{prefix}{}.{}.{}",
        version.major, version.minor, version.patch
    ))
}
pub(crate) fn rust_version(summary: &Summary) -> Option<Version> {
    let partial = summary.rust_version()?.to_partial();
    Some(Version::new(
        partial.major,
        partial.minor.unwrap_or_default(),
        partial.patch.unwrap_or_default(),
    ))
}

use crate::{Failure, Result, manifest::Declaration};
use core::cmp::Ordering;
use error_stack::ResultExt as _;
use semver::{BuildMetadata, Comparator, Op, Version, VersionReq};
pub(super) struct Release {
    pub version: Version,
    pub msrv: Option<Version>,
}
pub(super) const fn comparator(requirement: &VersionReq) -> Option<&Comparator> {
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
pub(super) fn upgrade(
    declaration: &Declaration,
    releases: &[Release],
    incompatible: bool,
) -> Option<String> {
    let requirement = &declaration.requirement;
    let current = comparator(requirement)?;
    let lower_bound = Version {
        major: current.major,
        minor: current.minor.unwrap_or_default(),
        patch: current.patch.unwrap_or_default(),
        pre: current.pre.clone(),
        build: BuildMetadata::EMPTY,
    };
    let release = releases.iter().find(|release| {
        release.version.cmp_precedence(&lower_bound) == Ordering::Greater
            && (incompatible || requirement.matches(&release.version))
            && declaration
                .msrv
                .as_ref()
                .zip(release.msrv.as_ref())
                .is_none_or(|(required, package)| package <= required)
    })?;
    let prefix = if current.op == Op::Tilde {
        "~"
    } else if current.op == Op::Exact {
        "="
    } else if declaration.existing.trim_start().starts_with('^') {
        "^"
    } else {
        ""
    };
    let version = &release.version;
    Some(format!(
        "{prefix}{}.{}.{}",
        version.major, version.minor, version.patch
    ))
}
pub(super) fn rust_version(raw: &str) -> Result<Version> {
    let normalized = match raw.split('.').count() {
        1 => format!("{raw}.0.0"),
        2 => format!("{raw}.0"),
        _ => raw.to_owned(),
    };
    Version::parse(&normalized)
        .change_context(Failure("invalid rust-version in sparse index"))
        .attach_with(|| raw.to_owned())
}

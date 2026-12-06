use super::Edit;
use crate::{Failure, Result, manifest::Manifest, projects};
use error_stack::{Report, ResultExt as _};
use std::{fs, io::Write as _, path::Path};
use tempfile::NamedTempFile;
pub(super) fn apply(manifest: &Manifest<'_>, edits: &[Edit<'_>]) -> Result<()> {
    let mut contents = manifest.contents.clone();
    let mut reverse_order: Vec<_> = edits.iter().collect();
    reverse_order.sort_unstable_by_key(|edit| core::cmp::Reverse(edit.requirement.span.start));
    for edit in reverse_order {
        let span = &edit.requirement.span;
        let original = manifest.contents.get(span.clone()).ok_or_else(|| {
            Report::new(Failure("invalid TOML value span")).attach(format!(
                "{} {}",
                manifest.path.display(),
                edit.declaration
            ))
        })?;
        let quote = if original.starts_with('\'') {
            '\''
        } else {
            '"'
        };
        contents.replace_range(span.clone(), &format!("{quote}{}{quote}", edit.replacement));
    }
    replace(&manifest.path, &manifest.contents, &contents)
}
fn replace(path: &Path, previous: &str, contents: &str) -> Result<()> {
    replace_inner(path, previous, contents).attach_with(|| path.display().to_string())
}
fn replace_inner(path: &Path, previous: &str, contents: &str) -> Result<()> {
    let failure = || Failure("could not write Cargo.toml");
    let original = fs::metadata(path).change_context_lazy(failure)?;
    let permissions = original.permissions();
    if permissions.readonly() {
        return Err(Report::new(Failure("Cargo.toml is read-only")));
    }
    let folder = projects::parent(path)?;
    let mut pending = NamedTempFile::new_in(folder).change_context_lazy(failure)?;
    pending
        .write_all(contents.as_bytes())
        .change_context_lazy(failure)?;
    pending
        .as_file()
        .set_permissions(permissions)
        .change_context_lazy(failure)?;
    pending.as_file().sync_all().change_context_lazy(failure)?;
    let current = fs::read_to_string(path).change_context_lazy(failure)?;
    if current != previous {
        return Err(Report::new(Failure(
            "Cargo.toml changed while planning the upgrade",
        )));
    }
    pending.persist(path).change_context_lazy(failure)?;
    Ok(())
}

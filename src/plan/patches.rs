use super::ManifestEdits;
use crate::{Failure, Result, engine};
use cargo::{GlobalContext, workspace::PatchLocation};
use error_stack::{Report, ResultExt as _};
use reqwest::Url;
use toml_edit::{Document, Item, Key, Value};
pub(super) fn project(context: &mut GlobalContext, changes: &ManifestEdits<'_, '_>) -> Result<()> {
    let mut edits = changes
        .edits
        .iter()
        .filter_map(|edit| Some((edit.declaration.section.patch_name()?, edit)))
        .peekable();
    if edits.peek().is_none() {
        return Ok(());
    }
    let patches = {
        let workspace = engine::workspace(&changes.manifest.path, context)?;
        engine::result(workspace.root_patch(), "could not load Cargo patches")?
    };
    let document = Document::parse(&*changes.manifest.contents)
        .change_context(Failure("could not read planned Cargo patches"))?;
    for (source, edit) in edits {
        let url = source_url(source, context)?;
        let key = &edit.declaration.key;
        if patches.get(&url).is_some_and(|entries| {
            entries.iter().any(|patch| {
                patch.dep.name_in_toml().as_str() == key
                    && matches!(patch.loc, PatchLocation::Config(_))
            })
        }) {
            continue;
        }
        let entry = document
            .get("patch")
            .and_then(|table| table.get(source))
            .and_then(|table| table.get(key))
            .ok_or_else(|| {
                Report::new(Failure("missing planned Cargo patch")).attach(key.clone())
            })?;
        let prefix = format!("patch.{}.{}", Key::new(source), Key::new(key));
        for field in ["package", "registry"] {
            if let Some(value) = entry.get(field).and_then(Item::as_str) {
                engine::configure(context, &format!("{prefix}.{field}={}", Value::from(value)))?;
            }
        }
        let version = Value::from(edit.replacement.as_str());
        engine::configure(context, &format!("{prefix}.version={version}"))?;
    }
    Ok(())
}
fn source_url(source: &str, context: &GlobalContext) -> Result<Url> {
    if source == "crates-io" {
        return "https://github.com/rust-lang/crates.io-index"
            .parse()
            .change_context(Failure("invalid crates.io index URL"));
    }
    if let Ok(url) = Url::parse(source) {
        return Ok(url);
    }
    engine::result(
        context.get_registry_index(source),
        "could not identify patched Cargo source",
    )
}

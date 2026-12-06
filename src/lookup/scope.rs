use alloc::collections::BTreeMap;
use cargo::{GlobalContext, config::ConfigValue};
use std::{
    env,
    path::{Path, PathBuf},
};
#[derive(Eq, Hash, PartialEq)]
pub(crate) struct Scope<'context> {
    home: &'context Path,
    certificate: Option<PathBuf>,
    proxy_certificate: Option<PathBuf>,
    settings: BTreeMap<&'context str, Setting<'context>>,
}
#[derive(Eq, Hash, PartialEq)]
struct Setting<'context> {
    origin: Option<&'context Path>,
    value: Value<'context>,
}
#[derive(Eq, Hash, PartialEq)]
enum Value<'context> {
    Integer(i64),
    Boolean(bool),
    Text(&'context str),
    List(Vec<Setting<'context>>),
    Table(BTreeMap<&'context str, Setting<'context>>),
}
pub(crate) fn external_credentials() -> bool {
    env::vars_os().any(|(key, _)| {
        let name = key.to_string_lossy().to_ascii_uppercase();
        name == "CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS"
            || name == "CARGO_REGISTRY_CREDENTIAL_PROVIDER"
            || (name.starts_with("CARGO_REGISTRIES_") && name.ends_with("_CREDENTIAL_PROVIDER"))
    })
}
impl<'context> Scope<'context> {
    pub fn for_context(
        context: &'context GlobalContext,
        uses_external_credentials: bool,
    ) -> Option<Self> {
        if uses_external_credentials
            || !context.network_allowed()
            || context.cli_unstable().no_index_update
        {
            return None;
        }
        let config = context.config().ok()?;
        let values = config.values();
        if values.get("registry").is_some_and(|registry| {
            credential_provider(registry)
                || registry
                    .table("registry")
                    .is_ok_and(|(fields, _)| fields.contains_key("global-credential-providers"))
        }) || values.get("registries").is_some_and(|registries| {
            registries.table("registries").map_or(true, |(entries, _)| {
                entries.values().any(credential_provider)
            })
        }) {
            return None;
        }
        let http = context.http_config().ok()?;
        Some(Self {
            home: context.cargo_home().as_path_unlocked(),
            certificate: http.cainfo.as_ref().map(|path| path.resolve(context.cwd())),
            proxy_certificate: http
                .proxy_cainfo
                .as_ref()
                .map(|path| path.resolve(context.cwd())),
            settings: values
                .iter()
                .map(|(key, value)| (key.as_str(), Setting::new(value)))
                .collect(),
        })
    }
}
fn credential_provider(value: &ConfigValue) -> bool {
    value.table("registry").map_or(true, |(fields, _)| {
        fields.contains_key("credential-provider")
    })
}
impl<'context> Setting<'context> {
    fn new(setting: &'context ConfigValue) -> Self {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "The key borrows the Cargo configuration instead of copying its values"
        )]
        let value = match setting {
            ConfigValue::Integer(value, _) => Value::Integer(*value),
            ConfigValue::Boolean(value, _) => Value::Boolean(*value),
            ConfigValue::String(value, _) => Value::Text(value),
            ConfigValue::List(list, _) => Value::List(list.iter().map(Self::new).collect()),
            ConfigValue::Table(table, _) => Value::Table(
                table
                    .iter()
                    .map(|(key, value)| (key.as_str(), Self::new(value)))
                    .collect(),
            ),
        };
        Self {
            origin: setting.definition().origin().as_path(),
            value,
        }
    }
}

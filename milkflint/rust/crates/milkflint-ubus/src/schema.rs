//! Optional JSON Schema (Draft 2020-12) metadata for ubus methods.
//!
//! Without the `schema` Cargo feature, [`WireSchema`] is an empty marker trait
//! implemented for every type, keeping `milkflintd`'s release binary free of
//! `schemars` code and data. With `--features schema`, every registered
//! method records generators for its argument and reply types so tests can
//! verify [`Policy`](crate::Policy) consistency and `milkflintd dev-schema` can emit one
//! manifest for TypeScript / Zod generation.

#[cfg(not(feature = "schema"))]
/// Marker for method argument and reply types (no-op without the `schema` feature).
pub trait WireSchema {}

#[cfg(not(feature = "schema"))]
impl<T: ?Sized> WireSchema for T {}

#[cfg(feature = "schema")]
/// Marker for method argument and reply types when emitting JSON Schemas.
pub trait WireSchema: schemars::JsonSchema {}

#[cfg(feature = "schema")]
impl<T: schemars::JsonSchema> WireSchema for T {}

#[cfg(feature = "schema")]
mod enabled {
    use std::any::TypeId;
    use std::collections::BTreeSet;
    use std::fmt;

    use schemars::generate::{Contract, SchemaSettings};
    use schemars::{Schema, json_schema};
    use serde::Serialize;
    use serde_json::Value;

    use crate::object::Object;
    use crate::policy::ArgType;

    /// Whether a method's argument or reply type is unit `()`, statically
    /// typed, or dynamic `serde_json::Value`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ShapeKind {
        Unit,
        Typed,
        Dynamic,
    }

    impl ShapeKind {
        fn of<T: 'static>() -> Self {
            if TypeId::of::<T>() == TypeId::of::<()>() {
                Self::Unit
            } else if TypeId::of::<T>() == TypeId::of::<Value>() {
                Self::Dynamic
            } else {
                Self::Typed
            }
        }

        const fn is_typed(self) -> bool {
            !matches!(self, Self::Dynamic)
        }
    }

    /// Schema metadata captured for one [`crate::object::Method`].
    #[derive(Clone, Copy)]
    pub(crate) struct MethodSchema {
        args_kind: ShapeKind,
        args_schema: fn() -> Schema,
        reply_kind: ShapeKind,
        reply_schema: fn() -> Schema,
    }

    fn unit_table_schema() -> Schema {
        json_schema!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    fn generate_args_schema<T: schemars::JsonSchema + 'static>() -> Schema {
        if TypeId::of::<T>() == TypeId::of::<()>() {
            return unit_table_schema();
        }
        let mut generator = SchemaSettings::draft2020_12()
            .with(|s| {
                s.contract = Contract::Deserialize;
            })
            .into_generator();
        generator.root_schema_for::<T>()
    }

    fn generate_reply_schema<T: schemars::JsonSchema + 'static>() -> Schema {
        if TypeId::of::<T>() == TypeId::of::<()>() {
            return unit_table_schema();
        }
        let mut generator = SchemaSettings::draft2020_12()
            .with(|s| {
                s.contract = Contract::Serialize;
            })
            .into_generator();
        generator.root_schema_for::<T>()
    }

    impl MethodSchema {
        /// Captures schema metadata for argument type `A` and reply type `R`.
        pub(crate) fn of<A: super::WireSchema + 'static, R: super::WireSchema + 'static>() -> Self {
            Self {
                args_kind: ShapeKind::of::<A>(),
                args_schema: generate_args_schema::<A>,
                reply_kind: ShapeKind::of::<R>(),
                reply_schema: generate_reply_schema::<R>,
            }
        }

        fn args(&self) -> Value {
            (self.args_schema)().to_value()
        }

        fn reply(&self) -> Value {
            (self.reply_schema)().to_value()
        }
    }

    /// One entry from a method's ubus [`crate::Policy`].
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    pub struct PolicyEntry {
        /// Argument name.
        pub name: &'static str,
        /// Blobmsg policy type name.
        #[serde(rename = "type")]
        pub ty: &'static str,
    }

    /// Manifest entry for a single ubus method.
    #[derive(Debug, Clone, Serialize)]
    pub struct MethodManifest {
        /// Method name.
        pub name: String,
        /// Registered ubus policy entries.
        pub policy: Vec<PolicyEntry>,
        /// Whether `A` is a concrete type (not `serde_json::Value`).
        pub args_typed: bool,
        /// Whether `R` is a concrete type (not `serde_json::Value`).
        pub reply_typed: bool,
        /// Draft 2020-12 JSON Schema for `A`.
        pub args: Value,
        /// Draft 2020-12 JSON Schema for `R`.
        pub reply: Value,
    }

    /// Manifest entry for a single ubus object.
    #[derive(Debug, Clone, Serialize)]
    pub struct ObjectManifest {
        /// Feature name from `milkflintd`.
        pub feature: String,
        /// Ubus object name (e.g. `milkflint.dns`).
        pub object: String,
        /// Its methods in registration order.
        pub methods: Vec<MethodManifest>,
    }

    /// Top-level schema manifest emitted by `milkflintd dev-schema`.
    #[derive(Debug, Clone, Serialize)]
    pub struct Manifest {
        /// Manifest format version.
        pub version: u32,
        /// Registered objects sorted by object name.
        pub objects: Vec<ObjectManifest>,
    }

    impl Manifest {
        /// Builds a sorted manifest (`version: 1`) from collected object manifests.
        pub fn from_objects(mut objects: Vec<ObjectManifest>) -> Self {
            objects.sort_by(|a, b| a.object.cmp(&b.object));
            Self {
                version: 1,
                objects,
            }
        }
    }

    impl Object {
        /// Produces this object's [`ObjectManifest`] for `feature`.
        pub fn manifest(&self, feature: &str) -> ObjectManifest {
            let methods = self
                .methods
                .iter()
                .map(|m| MethodManifest {
                    name: m.name.to_string(),
                    policy: m
                        .policy
                        .iter()
                        .map(|(name, ty)| PolicyEntry {
                            name,
                            ty: ty.as_str(),
                        })
                        .collect(),
                    args_typed: m.schema.args_kind.is_typed(),
                    reply_typed: m.schema.reply_kind.is_typed(),
                    args: m.schema.args(),
                    reply: m.schema.reply(),
                })
                .collect();
            ObjectManifest {
                feature: feature.to_owned(),
                object: self.name.to_string(),
                methods,
            }
        }
    }

    /// A discrepancy between a method's ubus [`crate::Policy`] and its typed
    /// Rust argument struct `A`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PolicyMismatch {
        /// Object name.
        pub object: String,
        /// Method name.
        pub method: String,
        /// Human-readable description of the mismatch.
        pub detail: String,
    }

    impl fmt::Display for PolicyMismatch {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{}.{}: {}", self.object, self.method, self.detail)
        }
    }

    /// What a schema's `$ref` leads to.
    fn resolve<'a>(root: &'a Value, mut schema: &'a Value) -> Option<&'a Value> {
        while let Some(to) = schema.get("$ref").and_then(Value::as_str) {
            schema = root.get("$defs")?.get(to.strip_prefix("#/$defs/")?)?;
        }
        Some(schema)
    }

    /// The JSON types a schema takes besides `null`; `None` when it doesn't
    /// say (a `Value`).
    fn json_types<'a>(root: &'a Value, schema: &'a Value) -> Option<BTreeSet<&'a str>> {
        let schema = resolve(root, schema)?;
        let mut types = BTreeSet::new();
        if let Some(variants) = ["anyOf", "oneOf"].iter().find_map(|key| schema.get(key)) {
            for variant in variants.as_array()? {
                types.extend(json_types(root, variant)?);
            }
        } else {
            match schema.get("type")? {
                Value::Array(many) => types.extend(many.iter().filter_map(Value::as_str)),
                one => types.extend(one.as_str()),
            }
        }
        let _ = types.remove("null");
        Some(types)
    }

    fn compatible(policy: ArgType, types: &BTreeSet<&str>) -> bool {
        let takes: &[&str] = match policy {
            ArgType::Any => return true,
            ArgType::String => &["string"],
            ArgType::Bool => &["boolean"],
            ArgType::Int16 | ArgType::Int32 | ArgType::Int64 => &["integer"],
            ArgType::Double => &["number", "integer"],
            ArgType::Array => &["array"],
            ArgType::Table => &["object"],
        };
        !types.is_empty() && types.iter().all(|ty| takes.contains(ty))
    }

    /// Checks every method of `obj` to verify its ubus [`crate::Policy`]
    /// agrees with its typed Rust argument struct `A`.
    pub fn check_policy_consistency(obj: &Object) -> Vec<PolicyMismatch> {
        let mut mismatches = Vec::new();
        let object_name = obj.name();

        for method in &obj.methods {
            let method_name = &*method.name;
            let push = |out: &mut Vec<PolicyMismatch>, detail: String| {
                out.push(PolicyMismatch {
                    object: object_name.to_owned(),
                    method: method_name.to_owned(),
                    detail,
                });
            };

            if method.schema.args_kind == ShapeKind::Unit {
                if !method.policy.is_empty() {
                    push(
                        &mut mismatches,
                        format!("handler takes `()` but policy declares {:?}", method.policy),
                    );
                }
                continue;
            }

            if method.schema.args_kind == ShapeKind::Dynamic {
                continue;
            }

            let root = method.schema.args();
            let args = resolve(&root, &root).unwrap_or(&root);
            let props = args.get("properties").and_then(Value::as_object);
            for (prop_name, prop_schema) in props.into_iter().flatten() {
                let policy = method.policy.iter().find(|(name, _)| *name == prop_name);
                let Some((_, policy_ty)) = policy else {
                    push(
                        &mut mismatches,
                        format!("args struct has field `{prop_name}` missing from ubus Policy"),
                    );
                    continue;
                };
                if let Some(types) = json_types(&root, prop_schema)
                    && !compatible(*policy_ty, &types)
                {
                    let ty = policy_ty.as_str();
                    push(
                        &mut mismatches,
                        format!(
                            "field `{prop_name}` has Policy `{ty}` incompatible with JSON Schema types {types:?}"
                        ),
                    );
                }
            }

            // a map takes any name
            let any_name = props.is_none() && args.get("additionalProperties").is_some();
            for (name, _) in method.policy {
                if !any_name && props.is_none_or(|p| !p.contains_key(*name)) {
                    push(
                        &mut mismatches,
                        format!("ubus Policy declares `{name}` which is absent from args struct"),
                    );
                }
            }
        }

        mismatches
    }
}

#[cfg(feature = "schema")]
pub use enabled::{
    Manifest, MethodManifest, ObjectManifest, PolicyEntry, PolicyMismatch, check_policy_consistency,
};

#[cfg(feature = "schema")]
pub(crate) use enabled::MethodSchema;

#[cfg(all(test, feature = "schema"))]
#[allow(
    dead_code,
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};

    use super::*;
    use crate::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};

    #[derive(Debug, Deserialize, schemars::JsonSchema)]
    struct GoodArgs {
        since: Option<i64>,
        name: String,
        flag: bool,
        payload: Option<Value>,
        items: Vec<String>,
        meta: Option<MetaArgs>,
    }

    #[derive(Debug, Deserialize, schemars::JsonSchema)]
    struct MetaArgs {
        tag: String,
    }

    #[derive(Debug, Serialize, schemars::JsonSchema)]
    struct ReplyWithOptions {
        required_nullable: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        optional_field: Option<u32>,
    }

    /// An object whose `op` takes `A` and has this policy.
    fn taking<A>(policy: &'static Policy) -> Object
    where
        A: serde::de::DeserializeOwned + schemars::JsonSchema + Send + 'static,
    {
        Object::new("test").method("op", policy, |_, _: A| {
            std::future::ready(Ok::<ReplyWithOptions, _>(ReplyWithOptions {
                required_nullable: None,
                optional_field: None,
            }))
        })
    }

    fn mismatches<A>(policy: &'static Policy) -> Vec<String>
    where
        A: serde::de::DeserializeOwned + schemars::JsonSchema + Send + 'static,
    {
        let found = check_policy_consistency(&taking::<A>(policy));
        found.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn serialize_vs_deserialize_option_contracts() {
        const GOOD_POLICY: &Policy = &[
            ("since", ArgType::Int32),
            ("name", ArgType::String),
            ("flag", ArgType::Bool),
            ("payload", ArgType::Any),
            ("items", ArgType::Array),
            ("meta", ArgType::Table),
        ];

        let obj = taking::<GoodArgs>(GOOD_POLICY);
        let manifest = obj.manifest("test");
        let m = manifest.methods.first().unwrap();

        assert!(m.args_typed);
        assert!(m.reply_typed);

        let args_req = m.args["required"].as_array().unwrap();
        assert!(args_req.contains(&json!("name")));
        assert!(args_req.contains(&json!("flag")));
        assert!(!args_req.contains(&json!("since")));

        let reply_req = m.reply["required"].as_array().unwrap();
        assert!(reply_req.contains(&json!("required_nullable")));
        assert!(!reply_req.contains(&json!("optional_field")));
    }

    #[test]
    fn a_policy_that_differs_from_the_arguments_is_found() {
        const GOOD: &Policy = &[
            ("since", ArgType::Int32),
            ("name", ArgType::String),
            ("flag", ArgType::Bool),
            ("payload", ArgType::Table),
            ("items", ArgType::Array),
            ("meta", ArgType::Table),
        ];
        const SHORT: &Policy = &[
            ("since", ArgType::String),
            ("flag", ArgType::Bool),
            ("payload", ArgType::Any),
            ("items", ArgType::Array),
            ("meta", ArgType::Table),
            ("ghost", ArgType::String),
        ];
        assert_eq!(mismatches::<GoodArgs>(GOOD), Vec::<String>::new());
        assert_eq!(
            mismatches::<GoodArgs>(SHORT),
            [
                "test.op: field `since` has Policy `string` incompatible with JSON Schema types {\"integer\"}",
                "test.op: args struct has field `name` missing from ubus Policy",
                "test.op: ubus Policy declares `ghost` which is absent from args struct",
            ]
        );
    }

    /// The shapes schemars writes: a `$ref`, a type or a list of them,
    /// `anyOf` and `oneOf`.
    #[test]
    fn a_fields_type_is_found_however_the_schema_says_it() {
        #[derive(Debug, Deserialize, schemars::JsonSchema)]
        #[allow(clippy::doc_markdown)]
        enum Mode {
            /// Each with a text of its own: a `oneOf`.
            Fast,
            /// Another.
            Slow,
        }
        #[derive(Debug, Deserialize, schemars::JsonSchema)]
        #[serde(untagged)]
        enum Either {
            Number(f64),
            Text(String),
        }
        #[derive(Debug, Deserialize, schemars::JsonSchema)]
        struct Shapes {
            mode: Option<Mode>,
            real: Option<f64>,
            either: Either,
        }
        const GOOD: &Policy = &[
            ("mode", ArgType::String),
            ("real", ArgType::Double),
            ("either", ArgType::Any),
        ];
        const BAD: &Policy = &[
            ("mode", ArgType::Int32),
            ("real", ArgType::Bool),
            ("either", ArgType::Double),
        ];
        assert_eq!(mismatches::<Shapes>(GOOD), Vec::<String>::new());
        let found = mismatches::<Shapes>(BAD);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[2].ends_with(r#"{"number", "string"}"#), "{found:?}");
    }

    #[test]
    fn arguments_without_fields_of_their_own() {
        const ONE: &Policy = &[("x", ArgType::String)];
        type Map = std::collections::BTreeMap<String, String>;
        assert_eq!(mismatches::<()>(NO_ARGS), Vec::<String>::new());
        assert_eq!(mismatches::<()>(ONE).len(), 1);
        assert_eq!(mismatches::<Value>(ONE), Vec::<String>::new());
        assert_eq!(mismatches::<Map>(ONE), Vec::<String>::new());
    }

    #[test]
    fn a_manifest_has_its_objects_in_order() {
        let nothing = |_: Call, (): ()| std::future::ready(Ok::<_, HandlerError>(()));
        let objects = ["b", "a"].map(|name| {
            Object::new(name)
                .method("op", NO_ARGS, nothing)
                .manifest("feature")
        });
        let manifest = serde_json::to_value(Manifest::from_objects(objects.into())).unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["objects"][0]["object"], "a");
        assert_eq!(manifest["objects"][1]["object"], "b");
        let empty = json!({"type": "object", "properties": {}, "additionalProperties": false});
        let method = &manifest["objects"][0]["methods"][0];
        assert_eq!(method["args"], empty);
        assert_eq!(method["reply"], empty);
        assert_eq!(method["args_typed"], true);
    }
}

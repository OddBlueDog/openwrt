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

    use schemars::Schema;
    use schemars::generate::{Contract, SchemaSettings};
    use serde::Serialize;
    use serde_json::{Map, Value, json};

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
        pub(crate) args_kind: ShapeKind,
        pub(crate) args_schema: fn() -> Schema,
        pub(crate) reply_kind: ShapeKind,
        pub(crate) reply_schema: fn() -> Schema,
    }

    impl fmt::Debug for MethodSchema {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("MethodSchema")
                .field("args_kind", &self.args_kind)
                .field("reply_kind", &self.reply_kind)
                .finish_non_exhaustive()
        }
    }

    fn unit_table_schema() -> Schema {
        Schema::try_from(json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        }))
        .unwrap_or_else(|_| Schema::from(true))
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
                .map(|m| {
                    let args =
                        serde_json::to_value((m.schema.args_schema)()).unwrap_or(Value::Bool(true));
                    let reply = serde_json::to_value((m.schema.reply_schema)())
                        .unwrap_or(Value::Bool(true));
                    MethodManifest {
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
                        args,
                        reply,
                    }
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

    fn resolve_ref<'a>(root: &'a Map<String, Value>, value: &'a Value) -> Option<&'a Value> {
        let mut current = value;
        let mut seen = BTreeSet::new();
        for _ in 0..16 {
            let Some(ref_str) = current
                .as_object()
                .and_then(|o| o.get("$ref"))
                .and_then(Value::as_str)
            else {
                return Some(current);
            };
            if !seen.insert(ref_str) {
                return None;
            }
            let name = ref_str.strip_prefix("#/$defs/")?;
            current = root.get("$defs")?.as_object()?.get(name)?;
        }
        None
    }

    fn is_null_schema(root: &Map<String, Value>, value: &Value) -> bool {
        let Some(resolved) = resolve_ref(root, value) else {
            return false;
        };
        resolved
            .as_object()
            .and_then(|o| o.get("type"))
            .and_then(Value::as_str)
            == Some("null")
    }

    fn schema_has_constraints(obj: &Map<String, Value>) -> bool {
        obj.contains_key("type")
            || obj.contains_key("enum")
            || obj.contains_key("const")
            || obj.contains_key("anyOf")
            || obj.contains_key("oneOf")
            || obj.contains_key("allOf")
    }

    fn json_types_for_schema(
        root: &Map<String, Value>,
        value: &Value,
        depth: u8,
    ) -> Option<Vec<&'static str>> {
        if depth > 12 {
            return None;
        }
        let resolved = resolve_ref(root, value)?;
        if resolved == &Value::Bool(true) {
            return None;
        }
        if resolved == &Value::Bool(false) {
            return Some(Vec::new());
        }
        let obj = resolved.as_object()?;
        if !schema_has_constraints(obj) {
            return None;
        }

        let mut types = Vec::new();
        if let Some(ty) = obj.get("type") {
            match ty {
                Value::String(s) => {
                    if let Some(mapped) = map_json_type(s)
                        && mapped != "null"
                    {
                        types.push(mapped);
                    }
                }
                Value::Array(items) => {
                    for item in items {
                        if let Some(s) = item.as_str()
                            && let Some(mapped) = map_json_type(s)
                            && mapped != "null"
                            && !types.contains(&mapped)
                        {
                            types.push(mapped);
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(const_val) = obj.get("const")
            && let Some(mapped) = map_value_type(const_val)
            && !types.contains(&mapped)
        {
            types.push(mapped);
        }

        if let Some(enum_vals) = obj.get("enum").and_then(Value::as_array) {
            for item in enum_vals {
                if let Some(mapped) = map_value_type(item)
                    && !types.contains(&mapped)
                {
                    types.push(mapped);
                }
            }
        }

        for key in ["anyOf", "oneOf"] {
            if let Some(variants) = obj.get(key).and_then(Value::as_array) {
                for variant in variants {
                    if is_null_schema(root, variant) {
                        continue;
                    }
                    let sub = json_types_for_schema(root, variant, depth.saturating_add(1))?;
                    for mapped in sub {
                        if !types.contains(&mapped) {
                            types.push(mapped);
                        }
                    }
                }
            }
        }

        if let Some(variants) = obj.get("allOf").and_then(Value::as_array) {
            for variant in variants {
                if let Some(sub) = json_types_for_schema(root, variant, depth.saturating_add(1)) {
                    for mapped in sub {
                        if !types.contains(&mapped) {
                            types.push(mapped);
                        }
                    }
                }
            }
        }

        Some(types)
    }

    fn map_json_type(s: &str) -> Option<&'static str> {
        match s {
            "string" => Some("string"),
            "boolean" => Some("boolean"),
            "integer" => Some("integer"),
            "number" => Some("number"),
            "array" => Some("array"),
            "object" => Some("object"),
            "null" => Some("null"),
            _ => None,
        }
    }

    fn map_value_type(v: &Value) -> Option<&'static str> {
        match v {
            Value::Null => None,
            Value::Bool(_) => Some("boolean"),
            Value::Number(n) => {
                if n.is_i64() || n.is_u64() {
                    Some("integer")
                } else {
                    Some("number")
                }
            }
            Value::String(_) => Some("string"),
            Value::Array(_) => Some("array"),
            Value::Object(_) => Some("object"),
        }
    }

    fn arg_type_compatible(arg_ty: ArgType, json_types: &[&'static str]) -> bool {
        if arg_ty == ArgType::Any {
            return true;
        }
        !json_types.is_empty()
            && json_types.iter().all(|jt| match arg_ty {
                ArgType::Any => true,
                ArgType::String => *jt == "string",
                ArgType::Bool => *jt == "boolean",
                ArgType::Int16 | ArgType::Int32 | ArgType::Int64 => *jt == "integer",
                ArgType::Double => *jt == "number" || *jt == "integer",
                ArgType::Array => *jt == "array",
                ArgType::Table => *jt == "object",
            })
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

            let schema_val =
                serde_json::to_value((method.schema.args_schema)()).unwrap_or(Value::Bool(true));
            let Some(root) = schema_val.as_object() else {
                continue;
            };
            let Some(resolved_obj) = resolve_ref(root, &schema_val).and_then(Value::as_object)
            else {
                push(
                    &mut mismatches,
                    "args schema does not resolve to an object".to_owned(),
                );
                continue;
            };

            let props = resolved_obj.get("properties").and_then(Value::as_object);
            let allows_extra = props.is_none()
                && resolved_obj.get("additionalProperties") != Some(&Value::Bool(false));

            if let Some(props) = props {
                for (prop_name, prop_schema) in props {
                    let Some((_, policy_ty)) =
                        method.policy.iter().find(|(name, _)| *name == prop_name)
                    else {
                        push(
                            &mut mismatches,
                            format!("args struct has field `{prop_name}` missing from ubus Policy"),
                        );
                        continue;
                    };

                    if let Some(json_types) = json_types_for_schema(root, prop_schema, 0)
                        && !arg_type_compatible(*policy_ty, &json_types)
                    {
                        push(
                            &mut mismatches,
                            format!(
                                "field `{prop_name}` has Policy `{}` incompatible with JSON Schema types {:?}",
                                policy_ty.as_str(),
                                json_types
                            ),
                        );
                    }
                }
            }

            for (policy_name, _) in method.policy {
                let in_props = props.is_some_and(|p| p.contains_key(*policy_name));
                if !in_props && !allows_extra {
                    push(
                        &mut mismatches,
                        format!(
                            "ubus Policy declares `{policy_name}` which is absent from args struct"
                        ),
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

    #[allow(clippy::unused_async)]
    async fn dummy(_: Call, _: GoodArgs) -> Result<ReplyWithOptions, HandlerError> {
        Ok(ReplyWithOptions {
            required_nullable: None,
            optional_field: None,
        })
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

        let obj = Object::new("test.contract").method("op", GOOD_POLICY, dummy);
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
    fn policy_consistency_catches_all_mismatch_kinds() {
        const GOOD_POLICY: &Policy = &[
            ("since", ArgType::Int32),
            ("name", ArgType::String),
            ("flag", ArgType::Bool),
            ("payload", ArgType::Table),
            ("items", ArgType::Array),
            ("meta", ArgType::Table),
        ];
        const MISSING_POLICY: &Policy = &[("since", ArgType::Int32)];
        const EXTRA_POLICY: &Policy = &[
            ("since", ArgType::Int32),
            ("name", ArgType::String),
            ("flag", ArgType::Bool),
            ("payload", ArgType::Table),
            ("items", ArgType::Array),
            ("meta", ArgType::Table),
            ("ghost", ArgType::String),
        ];
        const WRONG_TYPE: &Policy = &[
            ("since", ArgType::String),
            ("name", ArgType::String),
            ("flag", ArgType::Bool),
            ("payload", ArgType::Table),
            ("items", ArgType::Array),
            ("meta", ArgType::Table),
        ];
        const UNIT_BAD: &Policy = &[("x", ArgType::String)];

        let good = Object::new("test.good").method("op", GOOD_POLICY, dummy);
        assert_eq!(check_policy_consistency(&good), Vec::new());

        let missing = Object::new("test.missing").method("op", MISSING_POLICY, dummy);
        assert_ne!(check_policy_consistency(&missing), Vec::new());

        let extra = Object::new("test.extra").method("op", EXTRA_POLICY, dummy);
        assert!(
            check_policy_consistency(&extra)
                .iter()
                .any(|m| m.detail.contains("ghost"))
        );

        let wrong = Object::new("test.wrong").method("op", WRONG_TYPE, dummy);
        assert!(
            check_policy_consistency(&wrong)
                .iter()
                .any(|m| m.detail.contains("since"))
        );

        let unit = Object::new("test.unit").method("noop", UNIT_BAD, |_: Call, (): ()| async {
            Ok::<_, HandlerError>(())
        });
        assert_eq!(check_policy_consistency(&unit).len(), 1);

        let untyped = Object::new("test.raw").method("raw", NO_ARGS, |_: Call, _: Value| async {
            Ok::<_, HandlerError>(json!({}))
        });
        assert_eq!(check_policy_consistency(&untyped), Vec::new());
    }
}

use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The inferred JSON type of a field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonType {
    String,
    Number,
    Bool,
    Null,
    Object,
    Array,
    /// Conflicting non-null types observed across observations.
    Any,
}

/// Infer the JSON type of a single value.
pub fn infer_type(v: &Value) -> JsonType {
    match v {
        Value::String(_) => JsonType::String,
        Value::Number(_) => JsonType::Number,
        Value::Bool(_)   => JsonType::Bool,
        Value::Null      => JsonType::Null,
        Value::Object(_) => JsonType::Object,
        Value::Array(_)  => JsonType::Array,
    }
}

/// Per-field accumulation state.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct FieldAccum {
    /// Number of observations where this field was present and non-null.
    present:  u32,
    /// Number of observations where this field was present but null.
    nullable: u32,
    /// Number of observations where this field was absent.
    absent:   u32,
    /// The type seen (None if all observations were null).
    observed_type: Option<JsonType>,
    /// True if we've seen conflicting non-null types.
    type_conflict: bool,
    /// Nested schema for Object fields.
    nested: Option<SchemaAccumulator>,
}

impl FieldAccum {
    fn new() -> Self {
        Self {
            present:       0,
            nullable:      0,
            absent:        0,
            observed_type: None,
            type_conflict: false,
            nested:        None,
        }
    }

    fn observe(&mut self, v: &Value) {
        match v {
            Value::Null => {
                self.nullable += 1;
            }
            Value::Object(map) => {
                self.present += 1;
                let ty = JsonType::Object;
                self.merge_type(ty);
                let nested = self.nested.get_or_insert_with(SchemaAccumulator::new);
                nested.observe(&Value::Object(map.clone()));
            }
            other => {
                self.present += 1;
                self.merge_type(infer_type(other));
            }
        }
    }

    fn mark_absent(&mut self) {
        self.absent += 1;
    }

    fn merge_type(&mut self, ty: JsonType) {
        match &self.observed_type {
            None => {
                self.observed_type = Some(ty);
            }
            Some(existing) if *existing == ty => {
                // Same type — no conflict.
            }
            Some(_) => {
                self.type_conflict = true;
            }
        }
    }

    #[allow(dead_code)]
    fn total_observations(&self) -> u32 {
        self.present + self.nullable + self.absent
    }

    /// True if the field is present (non-absent) in ≥70% of observations.
    #[allow(dead_code)]
    fn is_required(&self) -> bool {
        let total = self.total_observations();
        if total == 0 {
            return false;
        }
        let present_count = self.present + self.nullable;
        (present_count as f32 / total as f32) >= 0.70
    }

    #[allow(dead_code)]
    fn is_nullable(&self) -> bool {
        self.nullable > 0
    }

    #[allow(dead_code)]
    fn json_type(&self) -> &str {
        if self.type_conflict {
            return "any";
        }
        match &self.observed_type {
            None                       => "null",
            Some(JsonType::String)     => "string",
            Some(JsonType::Number)     => "number",
            Some(JsonType::Bool)       => "boolean",
            Some(JsonType::Null)       => "null",
            Some(JsonType::Object)     => "object",
            Some(JsonType::Array)      => "array",
            Some(JsonType::Any)        => "any",
        }
    }
}

/// Accumulates schema observations for a single endpoint across multiple responses.
/// Can be serialised to JSON for storage in SQLite and deserialised to continue accumulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaAccumulator {
    fields: HashMap<String, FieldAccum>,
    /// Total top-level observations (including non-object responses).
    total: u32,
}

impl SchemaAccumulator {
    pub fn new() -> Self {
        Self {
            fields: HashMap::new(),
            total:  0,
        }
    }

    /// Observe one JSON value (typically a response body parsed from JSON).
    /// Non-object values (array, string, number) are recorded but don't populate fields.
    pub fn observe(&mut self, v: &Value) {
        self.total += 1;

        let Value::Object(map) = v else {
            // Non-object response — no field accumulation.
            return;
        };

        // Mark all fields present in this observation.
        let keys_seen: Vec<String> = map.keys().cloned().collect();
        for (key, val) in map {
            self.fields
                .entry(key.clone())
                .or_insert_with(FieldAccum::new)
                .observe(val);
        }

        // Mark absent for any field we've seen before but not in this observation.
        let absent_keys: Vec<String> = self
            .fields
            .keys()
            .filter(|k| !keys_seen.contains(k))
            .cloned()
            .collect();
        for key in absent_keys {
            self.fields.get_mut(&key).unwrap().mark_absent();
        }
    }

    /// Produce a JSON schema-like Value summarising accumulated observations.
    #[allow(dead_code)]
    pub fn schema(&self) -> Value {
        let mut properties = serde_json::Map::new();

        for (key, accum) in &self.fields {
            let mut field = serde_json::Map::new();
            field.insert("type".into(),     Value::String(accum.json_type().into()));
            field.insert("required".into(), Value::Bool(accum.is_required()));

            if accum.is_nullable() {
                field.insert("nullable".into(), Value::Bool(true));
            }

            if accum.json_type() == "object" {
                if let Some(nested) = &accum.nested {
                    field.insert("properties".into(), nested.schema()["properties"].clone());
                }
            }

            properties.insert(key.clone(), Value::Object(field));
        }

        serde_json::json!({
            "type": "object",
            "observations": self.total,
            "properties": properties,
        })
    }

    #[allow(dead_code)]
    pub fn total_observations(&self) -> u32 {
        self.total
    }
}

impl Default for SchemaAccumulator {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // ── infer_type ─────────────────────────────────────────────────────

    #[test]
    fn infer_string()  { assert_eq!(infer_type(&json!("hi")),  JsonType::String); }
    #[test]
    fn infer_number()  { assert_eq!(infer_type(&json!(42)),    JsonType::Number); }
    #[test]
    fn infer_bool()    { assert_eq!(infer_type(&json!(true)),  JsonType::Bool);   }
    #[test]
    fn infer_null()    { assert_eq!(infer_type(&json!(null)),  JsonType::Null);   }
    #[test]
    fn infer_object()  { assert_eq!(infer_type(&json!({})),    JsonType::Object); }
    #[test]
    fn infer_array()   { assert_eq!(infer_type(&json!([])),    JsonType::Array);  }

    // ── required threshold (70%) ───────────────────────────────────────

    #[test]
    fn field_required_at_70_percent() {
        let mut acc = SchemaAccumulator::new();
        for i in 0..10 {
            let v = if i < 7 { json!({"id": 1}) } else { json!({}) };
            acc.observe(&v);
        }
        let schema = acc.schema();
        assert_eq!(schema["properties"]["id"]["required"], json!(true));
    }

    #[test]
    fn field_optional_below_70_percent() {
        let mut acc = SchemaAccumulator::new();
        for i in 0..10 {
            let v = if i < 6 { json!({"meta": "x"}) } else { json!({}) };
            acc.observe(&v);
        }
        let schema = acc.schema();
        assert_eq!(schema["properties"]["meta"]["required"], json!(false));
    }

    // ── nullable ───────────────────────────────────────────────────────

    #[test]
    fn field_marked_nullable_when_sometimes_null() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!({"name": "alice"}));
        acc.observe(&json!({"name": null}));
        let schema = acc.schema();
        assert_eq!(schema["properties"]["name"]["nullable"], json!(true));
    }

    #[test]
    fn field_not_nullable_when_never_null() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!({"name": "alice"}));
        acc.observe(&json!({"name": "bob"}));
        let schema = acc.schema();
        assert!(schema["properties"]["name"]["nullable"].is_null()
            || schema["properties"]["name"]["nullable"] == json!(false));
    }

    // ── type conflicts ─────────────────────────────────────────────────

    #[test]
    fn type_conflict_becomes_any() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!({"id": "abc"}));
        acc.observe(&json!({"id": 123}));
        let schema = acc.schema();
        assert_eq!(schema["properties"]["id"]["type"], json!("any"));
    }

    #[test]
    fn consistent_type_preserved() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!({"count": 1}));
        acc.observe(&json!({"count": 2}));
        let schema = acc.schema();
        assert_eq!(schema["properties"]["count"]["type"], json!("number"));
    }

    // ── nested objects ─────────────────────────────────────────────────

    #[test]
    fn nested_object_schema_produced() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!({"user": {"name": "alice", "age": 30}}));
        acc.observe(&json!({"user": {"name": "bob",   "age": 25}}));
        let schema = acc.schema();
        assert_eq!(schema["properties"]["user"]["type"], json!("object"));
        assert!(schema["properties"]["user"]["properties"]["name"].is_object());
    }

    // ── edge cases ─────────────────────────────────────────────────────

    #[test]
    fn empty_body_does_not_panic() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!(null));
        acc.observe(&json!({}));
        let _ = acc.schema();
    }

    #[test]
    fn non_object_response_increments_total() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!([1, 2, 3]));
        assert_eq!(acc.total_observations(), 1);
    }

    // ── serialise roundtrip ────────────────────────────────────────────

    #[test]
    fn serialise_deserialise_roundtrip() {
        let mut acc = SchemaAccumulator::new();
        acc.observe(&json!({"id": 1, "name": "test"}));
        let s = serde_json::to_string(&acc).unwrap();
        let acc2: SchemaAccumulator = serde_json::from_str(&s).unwrap();
        assert_eq!(acc.schema(), acc2.schema());
    }
}

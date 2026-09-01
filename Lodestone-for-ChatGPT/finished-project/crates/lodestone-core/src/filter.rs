//! Payload filters.
//!
//! ```json
//! {"must": [{"key": "lang", "match": "en"}, {"key": "year", "range": {"gte": 2020}}],
//!  "must_not": [{"key": "tags", "any": ["draft", "spam"]}],
//!  "should": [{"has_id": [1, 2, 3]}, {"must": [...]}]}
//! ```
//!
//! `must`: every condition holds. `must_not`: none holds. `should`: if present, at least one
//! holds. A condition is a field test, `has_id`, or a nested filter. Keys may be dotted paths into
//! nested objects; when a path reaches an array, the test passes if any element passes.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};

const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(try_from = "Value", into = "Value")]
pub struct Filter {
    pub must: Vec<Condition>,
    pub should: Vec<Condition>,
    pub must_not: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    Field { key: String, test: Test },
    HasId(Vec<u64>),
    Nested(Filter),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Test {
    /// Equal to a string, number or boolean.
    Match(Value),
    /// Equal to any of the values.
    Any(Vec<Value>),
    /// A number within bounds.
    Range { gt: Option<f64>, gte: Option<f64>, lt: Option<f64>, lte: Option<f64> },
    /// The field is present (and not null) or absent.
    Exists(bool),
}

impl TryFrom<Value> for Filter {
    type Error = Error;

    fn try_from(v: Value) -> Result<Self> {
        parse_filter(&v, 0)
    }
}

impl From<Filter> for Value {
    fn from(f: Filter) -> Value {
        let mut m = Map::new();
        for (name, list) in [("must", f.must), ("should", f.should), ("must_not", f.must_not)] {
            if !list.is_empty() {
                m.insert(name.into(), Value::Array(list.into_iter().map(condition_to_value).collect()));
            }
        }
        Value::Object(m)
    }
}

fn condition_to_value(c: Condition) -> Value {
    match c {
        Condition::HasId(ids) => serde_json::json!({ "has_id": ids }),
        Condition::Nested(f) => f.into(),
        Condition::Field { key, test } => {
            let mut m = Map::new();
            m.insert("key".into(), Value::String(key));
            match test {
                Test::Match(v) => {
                    m.insert("match".into(), v);
                }
                Test::Any(vs) => {
                    m.insert("any".into(), Value::Array(vs));
                }
                Test::Exists(b) => {
                    m.insert("exists".into(), Value::Bool(b));
                }
                Test::Range { gt, gte, lt, lte } => {
                    let mut r = Map::new();
                    for (name, bound) in [("gt", gt), ("gte", gte), ("lt", lt), ("lte", lte)] {
                        if let Some(b) = bound {
                            r.insert(name.into(), serde_json::json!(b));
                        }
                    }
                    m.insert("range".into(), Value::Object(r));
                }
            }
            Value::Object(m)
        }
    }
}

fn err(msg: impl Into<String>) -> Error {
    Error::Filter(msg.into())
}

fn parse_filter(v: &Value, depth: usize) -> Result<Filter> {
    if depth > MAX_DEPTH {
        return Err(err(format!("filters can be nested at most {MAX_DEPTH} levels deep")));
    }
    let obj = v.as_object().ok_or_else(|| err("a filter must be an object"))?;
    let mut f = Filter::default();
    for (name, value) in obj {
        let list = match name.as_str() {
            "must" => &mut f.must,
            "should" => &mut f.should,
            "must_not" => &mut f.must_not,
            other => {
                return Err(err(format!("unknown filter clause {other:?}; use must, should or must_not")));
            }
        };
        let items = value.as_array().ok_or_else(|| err(format!("{name:?} must be a list of conditions")))?;
        for item in items {
            list.push(parse_condition(item, depth)?);
        }
    }
    Ok(f)
}

fn parse_condition(v: &Value, depth: usize) -> Result<Condition> {
    let obj = v.as_object().ok_or_else(|| err("a condition must be an object"))?;
    if let Some(ids) = obj.get("has_id") {
        if obj.len() != 1 {
            return Err(err("has_id cannot be combined with other keys in one condition"));
        }
        let ids = ids
            .as_array()
            .and_then(|a| a.iter().map(Value::as_u64).collect::<Option<Vec<_>>>())
            .ok_or_else(|| err("has_id must be a list of point ids"))?;
        return Ok(Condition::HasId(ids));
    }
    let Some(key) = obj.get("key") else {
        return parse_filter(v, depth + 1).map(Condition::Nested);
    };
    let key = key.as_str().filter(|k| !k.is_empty()).ok_or_else(|| err("key must be a non-empty string"))?;
    let tests: Vec<(&String, &Value)> = obj.iter().filter(|(k, _)| k.as_str() != "key").collect();
    let [(name, arg)] = tests.as_slice() else {
        return Err(err(format!("condition on {key:?} needs exactly one of match, any, range or exists")));
    };
    let test = match name.as_str() {
        "match" => Test::Match(scalar(arg, key)?),
        "any" => {
            let items = arg.as_array().ok_or_else(|| err(format!("any on {key:?} must be a list")))?;
            Test::Any(items.iter().map(|i| scalar(i, key)).collect::<Result<_>>()?)
        }
        "exists" => Test::Exists(
            arg.as_bool().ok_or_else(|| err(format!("exists on {key:?} must be true or false")))?,
        ),
        "range" => {
            let r = arg.as_object().ok_or_else(|| err(format!("range on {key:?} must be an object")))?;
            let mut bounds = [None; 4];
            for (bound, value) in r {
                let slot = match bound.as_str() {
                    "gt" => 0,
                    "gte" => 1,
                    "lt" => 2,
                    "lte" => 3,
                    other => {
                        return Err(err(format!("unknown range bound {other:?}; use gt, gte, lt or lte")));
                    }
                };
                bounds[slot] = Some(
                    value.as_f64().ok_or_else(|| err(format!("range bound {bound:?} must be a number")))?,
                );
            }
            if bounds.iter().all(Option::is_none) {
                return Err(err(format!("range on {key:?} needs at least one bound")));
            }
            Test::Range { gt: bounds[0], gte: bounds[1], lt: bounds[2], lte: bounds[3] }
        }
        other => {
            return Err(err(format!("unknown test {other:?} on {key:?}; use match, any, range or exists")));
        }
    };
    Ok(Condition::Field { key: key.to_string(), test })
}

fn scalar(v: &Value, key: &str) -> Result<Value> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(v.clone()),
        _ => Err(err(format!("values compared with {key:?} must be strings, numbers or booleans"))),
    }
}

/// Collects the values at a dotted path, flattening arrays on the way.
fn lookup<'a>(payload: &'a Map<String, Value>, key: &str, out: &mut Vec<&'a Value>) {
    fn walk<'a>(v: &'a Value, path: &[&str], out: &mut Vec<&'a Value>) {
        match (v, path) {
            (Value::Array(items), _) => items.iter().for_each(|i| walk(i, path, out)),
            (_, []) => out.push(v),
            (Value::Object(m), [first, rest @ ..]) => {
                if let Some(next) = m.get(*first) {
                    walk(next, rest, out);
                }
            }
            _ => {}
        }
    }
    let path: Vec<&str> = key.split('.').collect();
    if let Some(first) = payload.get(path[0]) {
        walk(first, &path[1..], out);
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

impl Test {
    fn check(&self, values: &[&Value]) -> bool {
        match self {
            Test::Exists(want) => values.iter().any(|v| !v.is_null()) == *want,
            Test::Match(m) => values.iter().any(|v| values_equal(v, m)),
            Test::Any(ms) => values.iter().any(|v| ms.iter().any(|m| values_equal(v, m))),
            Test::Range { gt, gte, lt, lte } => values.iter().filter_map(|v| v.as_f64()).any(|x| {
                gt.is_none_or(|b| x > b)
                    && gte.is_none_or(|b| x >= b)
                    && lt.is_none_or(|b| x < b)
                    && lte.is_none_or(|b| x <= b)
            }),
        }
    }
}

impl Condition {
    fn matches(&self, id: u64, payload: Option<&Map<String, Value>>) -> bool {
        match self {
            Condition::HasId(ids) => ids.contains(&id),
            Condition::Nested(f) => f.matches(id, payload),
            Condition::Field { key, test } => {
                let mut values = Vec::new();
                if let Some(p) = payload {
                    lookup(p, key, &mut values);
                }
                test.check(&values)
            }
        }
    }
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.must.is_empty() && self.should.is_empty() && self.must_not.is_empty()
    }

    pub fn matches(&self, id: u64, payload: Option<&Map<String, Value>>) -> bool {
        self.must.iter().all(|c| c.matches(id, payload))
            && !self.must_not.iter().any(|c| c.matches(id, payload))
            && (self.should.is_empty() || self.should.iter().any(|c| c.matches(id, payload)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn payload(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn filter(v: Value) -> Filter {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn must_should_must_not() {
        let p = payload(json!({"lang": "en", "year": 2023, "tags": ["rust", "db"], "meta": {"stars": 120}}));
        let yes = filter(json!({
            "must": [{"key": "lang", "match": "en"}, {"key": "year", "range": {"gte": 2020, "lt": 2024}}],
            "must_not": [{"key": "tags", "any": ["spam"]}],
            "should": [{"key": "meta.stars", "range": {"gt": 100}}, {"has_id": [999]}]
        }));
        assert!(yes.matches(1, Some(&p)));
        let no = filter(json!({"must": [{"key": "tags", "match": "python"}]}));
        assert!(!no.matches(1, Some(&p)));
        let should_none = filter(json!({"should": [{"key": "lang", "match": "de"}, {"has_id": [5]}]}));
        assert!(!should_none.matches(1, Some(&p)));
        assert!(should_none.matches(5, Some(&p)));
    }

    #[test]
    fn numbers_compare_by_value_and_arrays_match_any_element() {
        let p = payload(json!({"n": 3, "items": [{"price": 10}, {"price": 30}]}));
        assert!(filter(json!({"must": [{"key": "n", "match": 3.0}]})).matches(0, Some(&p)));
        assert!(filter(json!({"must": [{"key": "items.price", "range": {"gt": 20}}]})).matches(0, Some(&p)));
        assert!(!filter(json!({"must": [{"key": "items.price", "range": {"gt": 40}}]})).matches(0, Some(&p)));
    }

    #[test]
    fn exists_and_missing_payload() {
        let f = filter(json!({"must": [{"key": "a", "exists": false}]}));
        assert!(f.matches(0, None));
        assert!(f.matches(0, Some(&payload(json!({"a": null})))));
        assert!(!f.matches(0, Some(&payload(json!({"a": 1})))));
        assert!(!filter(json!({"must": [{"key": "a", "match": 1}]})).matches(0, None));
    }

    #[test]
    fn nested_filters() {
        let f = filter(json!({"should": [{"must": [{"key": "a", "match": 1}, {"key": "b", "match": 2}]}]}));
        assert!(f.matches(0, Some(&payload(json!({"a": 1, "b": 2})))));
        assert!(!f.matches(0, Some(&payload(json!({"a": 1, "b": 3})))));
    }

    #[test]
    fn helpful_errors() {
        let cases = [
            (json!({"must": {"key": "a"}}), "list"),
            (json!({"filter": []}), "unknown filter clause"),
            (json!({"must": [{"key": "a"}]}), "exactly one"),
            (json!({"must": [{"key": "a", "match": 1, "any": [1]}]}), "exactly one"),
            (json!({"must": [{"key": "a", "range": {"above": 1}}]}), "unknown range bound"),
            (json!({"must": [{"key": "a", "range": {}}]}), "at least one bound"),
            (json!({"must": [{"key": "a", "match": [1]}]}), "strings, numbers or booleans"),
            (json!({"must": [{"key": "a", "like": "x"}]}), "unknown test"),
            (json!({"must": [{"has_id": ["x"]}]}), "point ids"),
        ];
        for (v, expected) in cases {
            let e = serde_json::from_value::<Filter>(v.clone()).unwrap_err().to_string();
            assert!(e.contains(expected), "{v}: {e}");
        }
        let mut deep = json!({"must": [{"key": "a", "match": 1}]});
        for _ in 0..10 {
            deep = json!({"must": [deep]});
        }
        assert!(serde_json::from_value::<Filter>(deep).is_err());
    }

    #[test]
    fn serializes_back_to_the_same_filter() {
        let v = json!({"must": [{"key": "a", "range": {"gte": 1.0}}, {"has_id": [1]}],
                       "must_not": [{"should": [{"key": "b", "exists": true}]}]});
        let f = filter(v);
        let again: Filter = serde_json::from_value(serde_json::to_value(&f).unwrap()).unwrap();
        assert_eq!(f, again);
    }
}

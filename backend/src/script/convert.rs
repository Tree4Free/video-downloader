//! Conversions between `serde_json::Value` and Rune values.

use rune::Value;

/// Converts JSON into a Rune value. `null` becomes `None` so scripts can
/// uniformly use `match x { None => .., v => .. }` / `.is_none()` checks.
pub fn json_to_rune(v: serde_json::Value) -> Result<Value, String> {
    convert_json(v).map_err(|e| format!("value conversion failed: {e}"))
}

fn convert_json(v: serde_json::Value) -> Result<Value, rune::support::Error> {
    use serde_json::Value as J;
    Ok(match v {
        J::Null => rune::to_value(Option::<Value>::None)?,
        J::Bool(b) => rune::to_value(b)?,
        J::Number(n) => match n.as_i64() {
            Some(i) => rune::to_value(i)?,
            None => rune::to_value(n.as_f64().unwrap_or(0.0))?,
        },
        J::String(s) => rune::to_value(s)?,
        J::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                out.push(convert_json(x)?);
            }
            rune::to_value(out)?
        }
        J::Object(o) => {
            let mut obj = rune::runtime::Object::new();
            for (k, x) in o {
                obj.insert(rune::alloc::String::try_from(k.as_str())?, convert_json(x)?)?;
            }
            rune::to_value(obj)?
        }
    })
}

pub fn rune_to_json(v: &Value) -> Result<serde_json::Value, String> {
    serde_json::to_value(v).map_err(|e| {
        format!("value cannot be converted to JSON ({e}); only plain data (objects, vectors, strings, numbers, booleans, Option) can be passed")
    })
}

/// Unwraps a value returned from a script function: `Ok(x)` becomes `x`,
/// `Err(e)` becomes an error string and plain values are returned as-is.
pub fn unwrap_result(v: Value) -> Result<Value, String> {
    match rune::from_value::<Result<Value, Value>>(v.clone()) {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(describe_error_value(e)),
        Err(_) => Ok(v),
    }
}

fn describe_error_value(e: Value) -> String {
    if let Ok(s) = rune::from_value::<String>(e.clone()) {
        return s;
    }
    match serde_json::to_value(&e) {
        Ok(j) => j.to_string(),
        Err(_) => format!("{e:?}"),
    }
}

/// Converts any value to a display string: strings verbatim, everything else as JSON.
pub fn display(v: &Value) -> String {
    if let Ok(s) = rune::from_value::<String>(v.clone()) {
        return s;
    }
    match serde_json::to_value(v) {
        Ok(j) => j.to_string(),
        Err(_) => format!("{v:?}"),
    }
}

//! Lazy own-data-property reader. No getter, prototype or toJSON callback is invoked.
use std::borrow::Cow;

use core_formula::{Diagnostic, FieldValues, ReadBudget};
use js_sys::{Array, JsString, Object, Reflect, WeakSet};
use serde_json::{Map, Value as Json};
use wasm_bindgen::{JsCast, JsValue};

fn invalid() -> Diagnostic {
    Diagnostic {
        code: "TYPE".into(),
        message: "Formula values must be own JSON data properties".into(),
        position: None,
    }
}

fn own(object: &Object, key: &JsValue, enumerable_only: bool) -> Result<Option<(JsValue, bool)>, Diagnostic> {
    let descriptor = Reflect::get_own_property_descriptor(object, key).map_err(|_| invalid())?;
    if descriptor.is_undefined() {
        return Ok(None);
    }
    let descriptor: &Object = descriptor.dyn_ref().ok_or_else(invalid)?;
    let enumerable = Reflect::get(descriptor, &JsValue::from_str("enumerable"))
        .map_err(|_| invalid())?
        .as_bool()
        .unwrap_or(false);
    if enumerable_only && !enumerable {
        return Ok(None);
    }
    let value_key = JsValue::from_str("value");
    if !Object::has_own(descriptor, &value_key) {
        return Err(invalid());
    }
    let value = Reflect::get(descriptor, &value_key).map_err(|_| invalid())?;
    Ok(Some((value, enumerable)))
}

pub(crate) struct JsValues<'a>(pub(crate) &'a JsValue);
impl FieldValues for JsValues<'_> {
    fn read<'a>(&'a self, name: &str, budget: ReadBudget<'_>) -> Result<Option<Cow<'a, Json>>, Diagnostic> {
        if self.0.is_null() || self.0.is_undefined() {
            return Ok(None);
        }
        let object: &Object = self.0.dyn_ref().ok_or_else(invalid)?;
        let Some((value, _)) = own(object, &JsValue::from_str(name), false)? else {
            return Ok(None);
        };
        convert(value, budget).map(|value| Some(Cow::Owned(value)))
    }
}

fn limit() -> Diagnostic {
    Diagnostic {
        code: "LIMIT".into(),
        message: "Formula resource limit exceeded".into(),
        position: None,
    }
}

struct Meter<'a> {
    budget: ReadBudget<'a>,
    work: usize,
    output: usize,
}
impl Meter<'_> {
    fn work(&mut self, amount: usize) -> Result<(), Diagnostic> {
        self.work = self.work.checked_add(amount).ok_or_else(limit)?;
        self.budget.check_work(self.work)
    }
    fn output(&mut self, amount: usize) -> Result<(), Diagnostic> {
        self.output = self.output.checked_add(amount).ok_or_else(limit)?;
        self.budget.check_output(self.output)
    }
    fn string(&mut self, value: &JsString, quoted: bool) -> Result<String, Diagnostic> {
        let length = value.length();
        self.budget.check_work(self.work.saturating_add(length as usize))?;
        self.budget.check_output(self.output.saturating_add(length as usize))?;
        let mut bytes = 0;
        let mut index = 0;
        while index < length {
            let unit = value.char_code_at(index) as u16;
            bytes += match unit {
                0x0000..=0x007f => 1,
                0x0080..=0x07ff => 2,
                0xd800..=0xdbff => {
                    if index + 1 >= length || !(0xdc00..=0xdfff).contains(&(value.char_code_at(index + 1) as u16)) {
                        return Err(invalid());
                    }
                    index += 1;
                    4
                }
                0xdc00..=0xdfff => return Err(invalid()),
                _ => 3,
            };
            index += 1;
        }
        self.work(bytes)?;
        self.output(bytes + if quoted { 2 } else { 0 })?;
        value.as_string().ok_or_else(invalid)
    }
}

enum Task {
    Value(JsValue, usize),
    Array(Object, usize),
    Object(Object, Vec<String>),
}

fn convert(value: JsValue, budget: ReadBudget<'_>) -> Result<Json, Diagnostic> {
    let mut meter = Meter {
        budget,
        work: 0,
        output: 0,
    };
    let active = WeakSet::new();
    let mut tasks = vec![Task::Value(value, 0)];
    let mut results: Vec<Json> = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            Task::Value(value, depth) => {
                budget.check_depth(depth)?;
                if depth > 0 || value.is_object() {
                    meter.work(1)?;
                }
                if value.is_undefined() || value.is_null() {
                    if depth > 0 {
                        meter.output(4)?;
                    }
                    results.push(Json::Null);
                } else if let Some(boolean) = value.as_bool() {
                    if depth > 0 {
                        meter.output(if boolean { 4 } else { 5 })?;
                    }
                    results.push(Json::Bool(boolean));
                } else if let Some(number) = value.as_f64() {
                    let number = serde_json::Number::from_f64(number).ok_or_else(invalid)?;
                    if depth == 0 {
                        meter.work(1)?;
                    } else {
                        meter.output(number.as_str().len())?;
                    }
                    results.push(Json::Number(number));
                } else if value.is_string() {
                    let text = meter.string(value.unchecked_ref::<JsString>(), depth > 0)?;
                    results.push(Json::String(text));
                } else {
                    if value.is_function() {
                        return Err(invalid());
                    }
                    let object: Object = value.dyn_into().map_err(|_| invalid())?;
                    if active.has(&object) {
                        return Err(invalid());
                    }
                    active.add(&object);
                    if Array::is_array(&object) {
                        let length = own(&object, &JsValue::from_str("length"), false)?
                            .and_then(|(value, _)| value.as_f64())
                            .ok_or_else(invalid)?;
                        if length < 0.0 || length.fract() != 0.0 || length > u32::MAX as f64 {
                            return Err(invalid());
                        }
                        let length = length as usize;
                        meter.work(length)?;
                        meter.output(2 + length.saturating_sub(1))?;
                        budget.check_output(meter.output.saturating_add(length))?;
                        tasks.push(Task::Array(object.clone(), length));
                        for index in (0..length).rev() {
                            let value = own(&object, &JsValue::from_str(&index.to_string()), false)?
                                .map(|(value, _)| value)
                                .unwrap_or(JsValue::NULL);
                            tasks.push(Task::Value(value, depth + 1));
                        }
                    } else {
                        let keys = Reflect::own_keys(&object).map_err(|_| invalid())?;
                        budget.check_work(meter.work.saturating_add(keys.length() as usize))?;
                        let mut names = Vec::new();
                        let mut values = Vec::new();
                        for index in 0..keys.length() {
                            let key = keys.get(index);
                            if !key.is_string() {
                                continue;
                            }
                            let Some((value, enumerable)) = own(&object, &key, true)? else {
                                continue;
                            };
                            if !enumerable {
                                continue;
                            }
                            meter.work(1)?;
                            names.push(meter.string(key.unchecked_ref::<JsString>(), true)?);
                            values.push(value);
                        }
                        meter.output(2 + names.len() + names.len().saturating_sub(1))?;
                        tasks.push(Task::Object(object, names));
                        tasks.extend(values.into_iter().rev().map(|value| Task::Value(value, depth + 1)));
                    }
                }
            }
            Task::Array(object, length) => {
                let start = results.len().checked_sub(length).ok_or_else(invalid)?;
                let values = results.split_off(start);
                active.delete(&object);
                results.push(Json::Array(values));
            }
            Task::Object(object, keys) => {
                let start = results.len().checked_sub(keys.len()).ok_or_else(invalid)?;
                let values = results.split_off(start);
                let map: Map<String, Json> = keys.into_iter().zip(values).collect();
                active.delete(&object);
                results.push(Json::Object(map));
            }
        }
    }
    results.pop().ok_or_else(invalid)
}

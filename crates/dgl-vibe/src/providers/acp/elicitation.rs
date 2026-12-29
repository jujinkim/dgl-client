//! Supported subset of ACP form elicitation. Parse all fields up front.
//! A title is for display only; send the matching enum value back to ACP.
use super::*;

struct Field {
    name: String,
    form: QuestionForm,
    values: Vec<String>,
}

fn choices(schema: &Value, multiple: bool) -> Option<(Vec<Choice>, Vec<String>)> {
    let mut options = Vec::new();
    let mut values = Vec::new();
    let mut add = |value: &Value, title: Option<&Value>| {
        let value = value.as_str().filter(|s| nonempty(s))?;
        let label = match title {
            Some(t) => t.as_str()?,
            None => value,
        };
        options.push(Choice {
            label: label.into(),
            ..Default::default()
        });
        values.push(value.to_owned());
        Some(())
    };
    let key = if multiple { "anyOf" } else { "oneOf" };
    if let Some(items) = schema.get(key) {
        if schema.get("enum").is_some() || schema.get("enumNames").is_some() {
            return None;
        }
        for item in items.as_array()? {
            if !item.only(&["const", "title"]) {
                return None;
            }
            add(&item["const"], item.get("title"))?;
        }
    } else if let Some(items) = schema.get("enum") {
        let items = items.as_array()?;
        let names = schema.get("enumNames");
        if let Some(names) = names
            && names.as_array()?.len() != items.len()
        {
            return None;
        }
        for (index, item) in items.iter().enumerate() {
            add(item, names.map(|n| &n[index]))?;
        }
    } else if !multiple && schema.get("enumNames").is_none() {
        return Some((options, values));
    }
    (!options.is_empty() && values.iter().collect::<HashSet<_>>().len() == values.len())
        .then_some((options, values))
}

fn fields(p: &Value) -> Option<Vec<Field>> {
    let schema = &p["requestedSchema"];
    let properties = schema["properties"].as_object()?;
    let total = properties.len();
    if p["mode"] != "form"
        || !input::safe_question(p)
        || p.get("requestId").is_some()
        || !nonempty(p.s("message"))
        || schema["type"] != "object"
        || !schema.only(&[
            "type",
            "properties",
            "required",
            "$schema",
            "title",
            "description",
            "additionalProperties",
        ])
        || !(1..=16).contains(&total)
    {
        return None;
    }
    if let Some(required) = schema.get("required") {
        let keys = required.as_array()?;
        if keys.len() != total
            || !properties
                .keys()
                .all(|name| keys.iter().any(|entry| entry == name))
        {
            return None;
        }
    } else if total != 1 {
        return None;
    }
    let mut result = Vec::new();
    for (i, (name, field)) in properties.iter().enumerate() {
        if !nonempty(name) {
            return None;
        }
        let multiple = field["type"] == "array";
        let source = match field.s("type") {
            "string"
                if field.only(&["type", "title", "description", "enum", "enumNames", "oneOf"]) =>
            {
                field
            }
            "array"
                if field.only(&[
                    "type",
                    "title",
                    "description",
                    "items",
                    "minItems",
                    "maxItems",
                ]) && field["items"]["type"] == "string"
                    && field["items"].only(&["type", "enum", "enumNames", "anyOf"]) =>
            {
                &field["items"]
            }
            _ => return None,
        };
        let (options, values) = choices(source, multiple)?;
        // Never advertise a form whose constraints cannot be enforced by the client.
        if multiple
            && (field
                .get("minItems")
                .is_some_and(|n| n.as_u64().is_none_or(|n| n > 1))
                || field
                    .get("maxItems")
                    .is_some_and(|n| n.as_u64().is_none_or(|n| n < options.len() as u64)))
        {
            return None;
        }
        let title = field.s("title");
        let header = if total > 1 && title.is_empty() {
            name
        } else {
            title
        };
        let mut question = p.s("message").to_owned();
        if nonempty(field.s("description")) {
            question.push('\n');
            question.push_str(field.s("description"));
        }
        let form = QuestionForm {
            question,
            header: header.into(),
            custom: options.is_empty(),
            options,
            multiple,
            index: i + 1,
            total,
        };
        if !input::valid_form(&form) {
            return None;
        }
        result.push(Field {
            name: name.clone(),
            form,
            values,
        });
    }
    Some(result)
}

impl Session {
    pub(super) fn elicit(&mut self, p: &Value, sink: &mut dyn Sink) -> Result<Value> {
        let decline = json!({"action":"decline"});
        let Some(fields) = fields(p) else {
            return Ok(decline);
        };
        let mut content = json!({});
        for field in fields {
            let Some(answer) = self.question(&field.form, sink)? else {
                return Ok(decline);
            };
            content[field.name] = if field.form.multiple {
                json!(
                    answer
                        .selected
                        .iter()
                        .map(|&i| &field.values[i])
                        .collect::<Vec<_>>()
                )
            } else if let Some(&i) = answer.selected.first() {
                json!(field.values[i])
            } else {
                json!(answer.text)
            };
        }
        Ok(json!({"action":"accept","content":content}))
    }
}

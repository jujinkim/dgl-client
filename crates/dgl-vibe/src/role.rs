//! A project's role can carry guidance. Provider profiles must never carry it.
use serde_json::Value;

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= 48
        && !name.contains(char::is_control)
}

pub fn valid_prompt(prompt: &str) -> bool {
    prompt.chars().count() <= 256 && !prompt.contains(char::is_control)
}

pub fn profile(role: &Value) -> Value {
    let mut profile = role.clone();
    if let Some(fields) = profile.as_object_mut() {
        fields.remove("prompt");
    }
    profile
}

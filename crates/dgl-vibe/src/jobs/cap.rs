//! A ceiling for what one YOLO request may delegate while nobody is looking. Plans
//! over the usual limits always wait for an answer. Under YOLO they go on by
//! themselves afterwards, so a request could otherwise add tasks forever.
use super::*;

pub(crate) fn default() -> Value {
    json!({"mode":"warn","tasks":48})
}

/// Below 16 the usual limit would never ask, so a smaller number would do nothing.
pub(crate) fn valid(cap: &Value) -> bool {
    cap.exact(&["mode", "tasks"])
        && matches!(cap.s("mode"), "warn" | "block" | "off")
        && cap["tasks"]
            .as_i64()
            .is_some_and(|n| (16..=512).contains(&n))
}

/// From the project's own column. An older runner refuses unknown settings.
pub(crate) fn read(project: &Value) -> Value {
    serde_json::from_str(project.s("yoloCap"))
        .ok()
        .filter(valid)
        .unwrap_or_else(default)
}

/// The cap that this many tasks exceed. Runs from before the setting have none.
pub(super) fn exceeded(settings: &Value, total: i64) -> Option<&Value> {
    let cap = &settings["yoloCap"];
    (settings.flag("yolo") && valid(cap) && cap["mode"] != "off" && total > cap.i("tasks"))
        .then_some(cap)
}

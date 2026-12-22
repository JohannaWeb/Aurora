mod entries;
mod marks;

use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::node_create::v8_str;
use super::registry::NodeRegistry;

/// Backing state for `window.performance` (`now()`, `timeOrigin`, User Timing).
pub(super) struct PerformanceState {
    start_instant: Instant,
    time_origin_ms: f64,
    entries: Vec<StoredEntry>,
}

struct StoredEntry {
    name: String,
    entry_type: &'static str,
    start_time: f64,
    duration: f64,
    detail: Option<v8::Global<v8::Value>>,
}

impl PerformanceState {
    pub(super) fn new() -> Self {
        let time_origin_ms = crate::fetch::replay::start_time_ms().unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
        });
        Self {
            start_instant: Instant::now(),
            time_origin_ms,
            entries: Vec::new(),
        }
    }

    pub(super) fn now_ms(&self) -> f64 {
        if crate::fetch::replay::start_time_ms().is_some() {
            crate::clock::script_elapsed_ms()
        } else {
            self.start_instant.elapsed().as_secs_f64() * 1000.0
        }
    }

    fn latest_mark_time(&self, name: &str) -> Option<f64> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.entry_type == "mark" && e.name == name)
            .map(|e| e.start_time)
    }

    fn sorted_entries(&self, filter_type: Option<&str>, filter_name: Option<&str>) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                filter_type.is_none_or(|t| e.entry_type == t)
                    && filter_name.is_none_or(|n| e.name == n)
            })
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| {
            self.entries[a]
                .start_time
                .total_cmp(&self.entries[b].start_time)
                .then_with(|| a.cmp(&b))
        });
        indices
    }
}

/// Installs `Performance`, `PerformanceEntry`, `PerformanceMark`,
/// `PerformanceMeasure`, and `globalThis.performance`.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    registry: &NodeRegistry,
) {
    let entry_ctor = build_illegal_ctor(scope, "PerformanceEntry");
    let mark_ctor = v8::FunctionTemplate::new(scope, marks::construct_mark);
    mark_ctor.set_class_name(v8_str(scope, "PerformanceMark"));
    mark_ctor.inherit(entry_ctor);
    let measure_ctor = build_illegal_ctor(scope, "PerformanceMeasure");
    measure_ctor.inherit(entry_ctor);

    let perf_entry_fn = entry_ctor
        .get_function(scope)
        .expect("PerformanceEntry ctor");
    let perf_mark_fn = mark_ctor.get_function(scope).expect("PerformanceMark ctor");
    let perf_measure_fn = measure_ctor
        .get_function(scope)
        .expect("PerformanceMeasure ctor");

    global.set(
        scope,
        v8_str(scope, "PerformanceEntry").into(),
        perf_entry_fn.into(),
    );
    global.set(
        scope,
        v8_str(scope, "PerformanceMark").into(),
        perf_mark_fn.into(),
    );
    global.set(
        scope,
        v8_str(scope, "PerformanceMeasure").into(),
        perf_measure_fn.into(),
    );

    let perf_ctor = build_illegal_ctor(scope, "Performance");
    let proto = perf_ctor.prototype_template(scope);
    install_method(scope, proto, "now", 0, marks::perf_now);
    install_method(scope, proto, "mark", 1, marks::perf_mark);
    install_method(scope, proto, "measure", 1, marks::perf_measure);
    install_method(scope, proto, "clearMarks", 0, entries::perf_clear_marks);
    install_method(
        scope,
        proto,
        "clearMeasures",
        0,
        entries::perf_clear_measures,
    );
    install_method(scope, proto, "getEntries", 0, entries::perf_get_entries);
    install_method(
        scope,
        proto,
        "getEntriesByType",
        1,
        entries::perf_get_entries_by_type,
    );
    install_method(
        scope,
        proto,
        "getEntriesByName",
        1,
        entries::perf_get_entries_by_name,
    );
    install_method(scope, proto, "toJSON", 0, entries::perf_to_json);
    proto.set_accessor_with_configuration(
        v8_str(scope, "timeOrigin").into(),
        v8::AccessorConfiguration::new(marks::perf_time_origin),
    );

    let perf_ctor_fn = perf_ctor.get_function(scope).expect("Performance ctor");
    global.set(
        scope,
        v8_str(scope, "Performance").into(),
        perf_ctor_fn.into(),
    );

    let inst = perf_ctor
        .instance_template(scope)
        .new_instance(scope)
        .expect("performance instance");
    let perf_proto = perf_ctor_fn
        .get(scope, v8_str(scope, "prototype").into())
        .expect("Performance.prototype");
    let _ = inst.set_prototype(scope, perf_proto);

    let timing = build_timing_object(scope, registry.performance.borrow().time_origin_ms);
    let navigation = build_navigation_object(scope);
    inst.set(scope, v8_str(scope, "timing").into(), timing.into());
    inst.set(scope, v8_str(scope, "navigation").into(), navigation.into());
    global.set(scope, v8_str(scope, "performance").into(), inst.into());
}

fn build_illegal_ctor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let t = v8::FunctionTemplate::new(scope, illegal_constructor);
    t.set_class_name(v8_str(scope, name));
    t
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let msg = v8_str(scope, "Illegal constructor");
    let err = v8::Exception::type_error(scope, msg);
    scope.throw_exception(err);
}

fn install_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    proto: v8::Local<'s, v8::ObjectTemplate>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let fn_t = v8::FunctionTemplate::builder(callback)
        .length(length)
        .build(scope);
    proto.set(v8_str(scope, name).into(), fn_t.into());
}

fn registry_from_context(scope: &v8::PinScope<'_, '_>) -> Option<Rc<NodeRegistry>> {
    scope.get_current_context().get_slot::<NodeRegistry>()
}

fn build_timing_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    origin_ms: f64,
) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    let base = origin_ms.floor();
    let val = v8::Number::new(scope, base);
    for key in [
        "navigationStart",
        "fetchStart",
        "domainLookupStart",
        "domainLookupEnd",
        "connectStart",
        "connectEnd",
        "requestStart",
        "responseStart",
        "responseEnd",
        "domLoading",
        "domInteractive",
        "domContentLoadedEventStart",
        "domContentLoadedEventEnd",
        "domComplete",
        "loadEventStart",
        "loadEventEnd",
    ] {
        obj.set(scope, v8_str(scope, key).into(), val.into());
    }
    obj
}

fn build_navigation_object<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    let zero = v8::Integer::new(scope, 0);
    obj.set(scope, v8_str(scope, "type").into(), zero.into());
    obj.set(scope, v8_str(scope, "redirectCount").into(), zero.into());
    obj
}

fn entry_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    entry: &StoredEntry,
) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    let ctor_name = match entry.entry_type {
        "mark" => "PerformanceMark",
        "measure" => "PerformanceMeasure",
        _ => "PerformanceEntry",
    };
    let global = scope.get_current_context().global(scope);
    if let Some(ctor) = global
        .get(scope, v8_str(scope, ctor_name).into())
        .and_then(|v| v.to_object(scope))
        && let Some(proto) = ctor.get(scope, v8_str(scope, "prototype").into())
    {
        let _ = obj.set_prototype(scope, proto);
    }
    obj.set(
        scope,
        v8_str(scope, "name").into(),
        v8_str(scope, &entry.name).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "entryType").into(),
        v8_str(scope, entry.entry_type).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "startTime").into(),
        v8::Number::new(scope, entry.start_time).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "duration").into(),
        v8::Number::new(scope, entry.duration).into(),
    );
    if entry.entry_type == "mark" || entry.entry_type == "measure" {
        let detail = match &entry.detail {
            Some(global_val) => v8::Local::new(scope, global_val),
            None => v8::null(scope).into(),
        };
        obj.set(scope, v8_str(scope, "detail").into(), detail);
    }
    obj
}

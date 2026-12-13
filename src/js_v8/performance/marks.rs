use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::node_create::v8_str;

use super::{PerformanceState, StoredEntry, entry_to_v8, registry_from_context};

pub(super) fn perf_now(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    retval.set_double(registry.performance.borrow().now_ms());
}

pub(super) fn perf_time_origin(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    _args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let val = v8::Number::new(scope, registry.performance.borrow().time_origin_ms);
    retval.set(val.into());
}

pub(super) fn construct_mark(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let msg = v8_str(
            scope,
            "Failed to construct 'PerformanceMark': Please use the 'new' operator.",
        );
        let err = v8::Exception::type_error(scope, msg);
        scope.throw_exception(err);
        return;
    }
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    if let Some(entry) = parse_mark_entry(scope, &args, &registry.performance.borrow()) {
        retval.set(entry_to_v8(scope, &entry).into());
    }
}

fn parse_mark_entry(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    perf: &PerformanceState,
) -> Option<StoredEntry> {
    if args.length() < 1 {
        let msg = v8_str(
            scope,
            "Failed to execute 'mark' on 'Performance': 1 argument required, but only 0 present.",
        );
        let err = v8::Exception::type_error(scope, msg);
        scope.throw_exception(err);
        return None;
    }
    let name = args.get(0).to_rust_string_lossy(scope);
    let mut start_time = perf.now_ms();
    let mut detail = None;
    let opts = args.get(1);
    if !opts.is_undefined()
        && !opts.is_null()
        && let Some(obj) = opts.to_object(scope)
    {
        if let Some(st) = obj.get(scope, v8_str(scope, "startTime").into())
            && !st.is_undefined()
        {
            let Some(n) = st.number_value(scope) else {
                let msg = v8_str(scope, "Invalid startTime on PerformanceMark");
                let err = v8::Exception::type_error(scope, msg);
                scope.throw_exception(err);
                return None;
            };
            if n < 0.0 || !n.is_finite() {
                let msg = v8_str(scope, "mark startTime cannot be negative");
                let err = v8::Exception::type_error(scope, msg);
                scope.throw_exception(err);
                return None;
            }
            start_time = n;
        }
        if let Some(d) = obj.get(scope, v8_str(scope, "detail").into())
            && !d.is_undefined()
        {
            detail = Some(v8::Global::new(scope, d));
        }
    }
    Some(StoredEntry {
        name,
        entry_type: "mark",
        start_time,
        duration: 0.0,
        detail,
    })
}

pub(super) fn perf_mark(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let entry = {
        let perf = registry.performance.borrow();
        let Some(entry) = parse_mark_entry(scope, &args, &perf) else {
            return;
        };
        entry
    };
    let obj = entry_to_v8(scope, &entry);
    registry.performance.borrow_mut().entries.push(entry);
    retval.set(obj.into());
}

fn resolve_timestamp(
    scope: &mut v8::PinScope<'_, '_>,
    perf: &PerformanceState,
    val: v8::Local<v8::Value>,
) -> Option<f64> {
    if val.is_number() {
        let n = val.number_value(scope).unwrap_or(f64::NAN);
        if n < 0.0 || !n.is_finite() {
            let msg = v8_str(scope, "Timestamp cannot be negative");
            let err = v8::Exception::type_error(scope, msg);
            scope.throw_exception(err);
            return None;
        }
        return Some(n);
    }
    let mark_name = val.to_rust_string_lossy(scope);
    if let Some(t) = perf.latest_mark_time(&mark_name) {
        return Some(t);
    }
    throw_dom_exception(
        scope,
        "SyntaxError",
        &format!("The mark '{mark_name}' does not exist."),
    );
    None
}

pub(super) fn perf_measure(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if args.length() < 1 {
        let msg = v8_str(
            scope,
            "Failed to execute 'measure' on 'Performance': 1 argument required, but only 0 present.",
        );
        let err = v8::Exception::type_error(scope, msg);
        scope.throw_exception(err);
        return;
    }
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let name = args.get(0).to_rust_string_lossy(scope);
    let arg1 = args.get(1);
    let arg2 = args.get(2);

    let entry = {
        let perf = registry.performance.borrow();
        let now = perf.now_ms();
        let mut detail = None;
        let (start_time, duration) = if arg1.is_object() && !arg1.is_null() {
            let obj = arg1.to_object(scope).unwrap();
            if let Some(d) = obj.get(scope, v8_str(scope, "detail").into())
                && !d.is_undefined()
            {
                detail = Some(v8::Global::new(scope, d));
            }
            let start_val = obj
                .get(scope, v8_str(scope, "start").into())
                .filter(|v| !v.is_undefined());
            let end_val = obj
                .get(scope, v8_str(scope, "end").into())
                .filter(|v| !v.is_undefined());
            let dur_val = obj
                .get(scope, v8_str(scope, "duration").into())
                .filter(|v| !v.is_undefined());
            let duration_opt = dur_val.map(|v| v.number_value(scope).unwrap_or(0.0));
            match (start_val, end_val, duration_opt) {
                (Some(s), Some(e), _) => {
                    let Some(st) = resolve_timestamp(scope, &perf, s) else {
                        return;
                    };
                    let Some(et) = resolve_timestamp(scope, &perf, e) else {
                        return;
                    };
                    (st, et - st)
                }
                (Some(s), None, Some(d)) => {
                    let Some(st) = resolve_timestamp(scope, &perf, s) else {
                        return;
                    };
                    (st, d)
                }
                (None, Some(e), Some(d)) => {
                    let Some(et) = resolve_timestamp(scope, &perf, e) else {
                        return;
                    };
                    (et - d, d)
                }
                (Some(s), None, None) => {
                    let Some(st) = resolve_timestamp(scope, &perf, s) else {
                        return;
                    };
                    (st, now - st)
                }
                (None, Some(e), None) => {
                    let Some(et) = resolve_timestamp(scope, &perf, e) else {
                        return;
                    };
                    (0.0, et)
                }
                (None, None, _) => {
                    let msg = v8_str(scope, "measure options require at least start or end");
                    let err = v8::Exception::type_error(scope, msg);
                    scope.throw_exception(err);
                    return;
                }
            }
        } else {
            let start_time = if arg1.is_undefined() || arg1.is_null() {
                0.0
            } else {
                let Some(st) = resolve_timestamp(scope, &perf, arg1) else {
                    return;
                };
                st
            };
            let end_time = if arg2.is_undefined() || arg2.is_null() {
                now
            } else {
                let Some(et) = resolve_timestamp(scope, &perf, arg2) else {
                    return;
                };
                et
            };
            (start_time, end_time - start_time)
        };
        StoredEntry {
            name,
            entry_type: "measure",
            start_time,
            duration,
            detail,
        }
    };

    let obj = entry_to_v8(scope, &entry);
    registry.performance.borrow_mut().entries.push(entry);
    retval.set(obj.into());
}

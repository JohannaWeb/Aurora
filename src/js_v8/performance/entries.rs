use crate::js_v8::node_create::v8_str;

use super::{
    PerformanceState, build_navigation_object, build_timing_object, entry_to_v8,
    registry_from_context,
};

fn clear_by_type(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    entry_type: &str,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let name_arg = args.get(0);
    let filter_name = if name_arg.is_undefined() {
        None
    } else {
        Some(name_arg.to_rust_string_lossy(scope))
    };
    registry.performance.borrow_mut().entries.retain(|e| {
        e.entry_type != entry_type || filter_name.as_deref().is_some_and(|n| e.name != n)
    });
}

pub(super) fn perf_clear_marks(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    clear_by_type(scope, &args, "mark");
}

pub(super) fn perf_clear_measures(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    clear_by_type(scope, &args, "measure");
}

fn return_entries<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    perf: &PerformanceState,
    filter_type: Option<&str>,
    filter_name: Option<&str>,
    mut retval: v8::ReturnValue,
) {
    let indices = perf.sorted_entries(filter_type, filter_name);
    let items: Vec<v8::Local<v8::Value>> = indices
        .into_iter()
        .map(|i| entry_to_v8(scope, &perf.entries[i]).into())
        .collect();
    retval.set(v8::Array::new_with_elements(scope, &items).into());
}

pub(super) fn perf_get_entries(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    return_entries(scope, &registry.performance.borrow(), None, None, retval);
}

pub(super) fn perf_get_entries_by_type(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let ty = args.get(0).to_rust_string_lossy(scope);
    return_entries(
        scope,
        &registry.performance.borrow(),
        Some(&ty),
        None,
        retval,
    );
}

pub(super) fn perf_get_entries_by_name(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let name = args.get(0).to_rust_string_lossy(scope);
    let type_arg = args.get(1);
    let ty = if type_arg.is_undefined() {
        None
    } else {
        Some(type_arg.to_rust_string_lossy(scope))
    };
    return_entries(
        scope,
        &registry.performance.borrow(),
        ty.as_deref(),
        Some(&name),
        retval,
    );
}

pub(super) fn perf_to_json(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let origin_ms = registry.performance.borrow().time_origin_ms;
    let origin_val = v8::Number::new(scope, origin_ms);
    let timing = build_timing_object(scope, origin_ms);
    let navigation = build_navigation_object(scope);
    let obj = v8::Object::new(scope);
    obj.set(scope, v8_str(scope, "timeOrigin").into(), origin_val.into());
    obj.set(scope, v8_str(scope, "timing").into(), timing.into());
    obj.set(scope, v8_str(scope, "navigation").into(), navigation.into());
    retval.set(obj.into());
}

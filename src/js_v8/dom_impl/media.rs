//! `HTMLMediaElement` and `HTMLVideoElement`. Members whose types the IDL
//! generator does not know are in [`crate::js_v8::media_element`].

use super::resources::{cors_attribute, set_cors_attribute};
use super::{Dom, Scope, attribute, set_attribute};
use crate::dom::NodePtr;
use crate::js_v8::bindings::{Error, Fallible, HTMLMediaElementMembers, HTMLVideoElementMembers};
use crate::js_v8::media_element::{run_on, with_element};
use crate::js_v8::media_source::can_play_type;
use crate::js_v8::registry::NodeRegistry;
use std::rc::Rc;

/// Playback rates outside this range are refused, as in Chrome.
const RATES: std::ops::RangeInclusive<f64> = 0.0625..=16.0;

type Registry<'a> = &'a Rc<NodeRegistry>;

impl HTMLMediaElementMembers for Dom {
    reflect_url!(src, set_src, "src");

    fn current_src(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<String> {
        Ok(with_element(registry, this, |el| {
            el.steps.current_src.clone()
        }))
    }

    fn cross_origin(_: Scope, _: Registry, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(cors_attribute(this))
    }

    fn set_cross_origin(
        _: Scope,
        registry: Registry,
        this: &NodePtr,
        value: Option<String>,
    ) -> Fallible<()> {
        set_cors_attribute(registry, this, value);
        Ok(())
    }

    fn network_state(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<u16> {
        Ok(with_element(registry, this, |el| {
            el.steps.network_state as u16
        }))
    }

    fn preload(_: Scope, _: Registry, this: &NodePtr) -> Fallible<String> {
        let preload = attribute(this, "preload").map(|value| value.to_ascii_lowercase());
        Ok(match preload.as_deref() {
            Some("" | "auto") => "auto",
            Some("none") => "none",
            _ => "metadata",
        }
        .to_string())
    }

    fn set_preload(_: Scope, registry: Registry, this: &NodePtr, value: String) -> Fallible<()> {
        set_attribute(registry, this, "preload", &value);
        Ok(())
    }

    fn load(scope: Scope, registry: Registry, this: &NodePtr) -> Fallible<()> {
        run_on(scope, registry, this, |steps| steps.load(true));
        Ok(())
    }

    fn can_play_type(_: Scope, _: Registry, _: &NodePtr, mime: String) -> Fallible<String> {
        Ok(can_play_type(&mime).to_string())
    }

    fn ready_state(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<u16> {
        Ok(with_element(registry, this, |el| {
            el.steps.ready_state as u16
        }))
    }

    fn seeking(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<bool> {
        Ok(with_element(registry, this, |el| el.steps.seeking))
    }

    fn current_time(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<f64> {
        Ok(with_element(registry, this, |el| el.steps.current_time()))
    }

    fn set_current_time(
        scope: Scope,
        registry: Registry,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        run_on(scope, registry, this, |steps| steps.set_current_time(value));
        Ok(())
    }

    fn duration(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<f64> {
        Ok(with_element(registry, this, |el| el.steps.duration))
    }

    fn paused(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<bool> {
        Ok(with_element(registry, this, |el| el.steps.paused))
    }

    fn default_playback_rate(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<f64> {
        Ok(with_element(registry, this, |el| el.steps.default_rate))
    }

    fn set_default_playback_rate(
        scope: Scope,
        registry: Registry,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        run_on(scope, registry, this, |steps| steps.set_default_rate(value));
        Ok(())
    }

    fn playback_rate(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<f64> {
        Ok(with_element(registry, this, |el| el.steps.rate))
    }

    fn set_playback_rate(
        scope: Scope,
        registry: Registry,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        if !RATES.contains(&value) {
            return Err(Error::Dom {
                name: "NotSupportedError",
                message: format!("The provided playback rate ({value}) is not supported."),
            });
        }
        run_on(scope, registry, this, |steps| steps.set_rate(value));
        Ok(())
    }

    fn ended(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<bool> {
        Ok(with_element(registry, this, |el| el.steps.ended))
    }

    reflect_bool!(autoplay, set_autoplay, "autoplay");

    reflect_bool!(r#loop, set_loop, "loop");

    fn pause(scope: Scope, registry: Registry, this: &NodePtr) -> Fallible<()> {
        run_on(scope, registry, this, |steps| steps.pause());
        Ok(())
    }

    reflect_bool!(controls, set_controls, "controls");

    fn volume(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<f64> {
        Ok(with_element(registry, this, |el| el.steps.volume))
    }

    fn set_volume(scope: Scope, registry: Registry, this: &NodePtr, value: f64) -> Fallible<()> {
        if !(0.0..=1.0).contains(&value) {
            return Err(Error::Dom {
                name: "IndexSizeError",
                message: format!("The volume provided ({value}) is outside the range [0, 1]."),
            });
        }
        run_on(scope, registry, this, |steps| steps.set_volume(value));
        Ok(())
    }

    fn muted(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<bool> {
        Ok(with_element(registry, this, |el| el.steps.muted))
    }

    fn set_muted(scope: Scope, registry: Registry, this: &NodePtr, value: bool) -> Fallible<()> {
        run_on(scope, registry, this, |steps| steps.set_muted(value));
        Ok(())
    }

    reflect_bool!(default_muted, set_default_muted, "muted");
}

impl HTMLVideoElementMembers for Dom {
    fn video_width(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<u32> {
        Ok(with_element(registry, this, |el| el.steps.size.0))
    }

    fn video_height(_: Scope, registry: Registry, this: &NodePtr) -> Fallible<u32> {
        Ok(with_element(registry, this, |el| el.steps.size.1))
    }
}

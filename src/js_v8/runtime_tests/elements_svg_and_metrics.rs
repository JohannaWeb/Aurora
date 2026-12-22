use super::blank_dom;
use crate::html::Parser;
use crate::js_v8::V8Runtime;

#[test]
fn v8_exposes_youtube_bootstrap_constructor_and_config_shape() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            [
                Object.getOwnPropertyNames(Element.prototype).indexOf('style') >= 0,
                typeof document.createElement('div').style.cssText,
                // A plain object's `style` is an ordinary property: the old
                // callable `Object.prototype.style` shim was removed (it leaked
                // into Polymer's rawProps.style), so this stays `undefined:undefined`.
                (() => { const o = {}; o.style = 'display: block'; return o.style.cssText + ':' + typeof o.style.call; })(),
                (ytcfg.set({WEB_PLAYER_CONTEXT_CONFIGS: {OTHER: {contextId: 'OTHER'}}}), typeof ytcfg.get('WEB_PLAYER_CONTEXT_CONFIGS').WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH.serializedExperimentIds),
                ytcfg.get('WEB_PLAYER_CONTEXT_CONFIGS').WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH.serializedExperimentFlags,
                ytcfg.get('WEB_PLAYER_CONTEXT_CONFIGS').WEB_PLAYER_CONTEXT_CONFIG_ID_UNKNOWN.serializedExperimentFlags,
                // Built-ins stay standard: no Object.prototype.some, and
                // WeakMap rejects primitive keys.
                typeof ({}).some,
                (() => { try { new WeakMap().set('dom-repeat', 7); return 'set'; } catch (e) { return e.name; } })(),
                typeof ytcfg.set
            ].join('|')
            "#
        ),
        Ok("true|string|undefined:undefined|string|0|0|undefined|TypeError|function".to_string())
    );
}

#[test]
fn v8_supports_svg_namespace_attribute_methods() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
            path.setAttributeNS(null, 'd', 'M0 0L1 1');
            path.setAttributeNS('http://www.w3.org/1999/xlink', 'href', '#icon');
            const before = [
                path.getAttribute('d'),
                path.getAttributeNS(null, 'd'),
                path.getAttributeNS('http://www.w3.org/1999/xlink', 'href'),
                path.hasAttributeNS(null, 'd'),
                typeof path.style.cssText
            ].join('|');
            path.removeAttributeNS(null, 'd');
            return before + '|' + path.hasAttribute('d');
            })()
            "#
        ),
        Ok("M0 0L1 1|M0 0L1 1|#icon|true|string|false".to_string())
    );
}

#[test]
fn v8_create_element_ns_exposes_svg_shape() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
                const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
                const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
                return [
                    svg.namespaceURI,
                    svg instanceof SVGElement,
                    path.namespaceURI,
                    path instanceof SVGElement
                ].join('|');
            })()
            "#
        ),
        Ok("http://www.w3.org/2000/svg|true|http://www.w3.org/2000/svg|true".to_string())
    );
}

#[test]
fn v8_element_style_survives_custom_element_prototype_swap() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            // The upgrade swaps the wrapper's prototype to the class; `style`
            // must still resolve (via Element.prototype) to the native
            // declaration. A class that *overrides* `style` wins, as in
            // browsers — see v8_element_style_is_a_prototype_accessor_not_an_own_property.
            class StyleProbe extends HTMLElement {
                connectedCallback() {
                    this.style.cssText = 'color: red';
                    this.__probe = this.getAttribute('style') + '|' + typeof this.style.cssText;
                }
            }
            customElements.define('style-probe', StyleProbe);
            const el = document.createElement('style-probe');
            document.body.appendChild(el);
            return el.__probe;
            })()
            "#
        ),
        Ok("color: red|string".to_string())
    );
}

#[test]
fn v8_exposes_common_element_metric_and_attribute_probes() {
    let dom = Parser::new("<html><body><div id='box' hidden data-token='abc'></div></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const box = document.getElementById('box');
            [
                box.hasAttributes(),
                box.hidden,
                box.tabIndex,
                box.offsetWidth,
                box.clientHeight,
                box.scrollTop,
                typeof box.normalize
            ].join('|')
            "#
        ),
        // tabIndex is -1: a div is not focusable without a tabindex attribute.
        Ok("true|true|-1|0|0|0|function".to_string())
    );
}

#[test]
fn v8_connected_custom_elements_get_metric_fallbacks() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const regular = document.createElement('div');
            const custom = document.createElement('metric-probe');
            const before = custom.clientWidth;
            document.body.appendChild(custom);
            return [
                regular.clientWidth,
                before,
                custom.clientWidth > 0,
                custom.offsetWidth === custom.clientWidth
            ].join('|');
            })()
            "#
        ),
        Ok("0|0|true|true".to_string())
    );
}

#[test]
fn v8_hydrates_dataset_from_data_attributes() {
    let dom = Parser::new(
        "<html><body><div id='item' data-video-id='abc' data-session='xyz'></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const item = document.getElementById('item');
            item.dataset.videoId + '|' + item.dataset.session
            "#
        ),
        Ok("abc|xyz".to_string())
    );
}

#[test]
fn v8_decorates_video_elements_with_media_surface() {
    let dom = Parser::new("<html><body><video id='player' src='clip.mp4'></video></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const player = document.getElementById('player');
            [
                typeof player.play,
                typeof player.pause,
                player.canPlayType('video/mp4'),
                player.canPlayType('video/mp4; codecs="avc1.4d401f"'),
                player.canPlayType('video/mp4; codecs="hev1.1.6.L93.B0"'),
                player.videoWidth,
                player.readyState,
                player.buffered.length
            ].join('|')
            "#
        ),
        Ok("function|function|maybe|probably||0|0|0".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const player = document.getElementById('player');
            player.play();
            return String(player.paused);
            })()
            "#
        ),
        Ok("false".to_string())
    );
}

#[test]
fn v8_supports_element_attributes_named_node_map() {
    let dom =
        Parser::new("<html><body><div id='app' class='one'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const el = document.getElementById('app');
            const attrs = el.attributes;
            const before = [
                attrs.length,
                attrs.getNamedItem('id').value,
                attrs.item(0).name ? 'item' : 'missing'
            ].join(':');
            attrs.removeNamedItem('id');
            const ready = document.createAttribute('data-ready');
            ready.value = before;
            attrs.setNamedItem(ready);
            [
                before,
                el.hasAttribute('id'),
                el.getAttribute('data-ready'),
                el.attributes.length
            ].join('|')
            "#
        ),
        Ok("2:app:item|false|2:app:item|2".to_string())
    );
}

#[test]
fn v8_element_style_is_a_prototype_accessor_not_an_own_property() {
    // An own `style` data property on every wrapper shadowed custom-element
    // class accessors; YouTube's wrapped components then captured the
    // declaration object as a user-supplied `style` prop and crashed their
    // host render.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const div = document.createElement('div');
            const own = Object.prototype.hasOwnProperty.call(div, 'style');
            div.style.width = '5px';
            div.style = 'height: 7px';
            function Wrapped() { HTMLElement.call(this); }
            Wrapped.prototype = Object.create(HTMLElement.prototype);
            Wrapped.prototype.constructor = Wrapped;
            Object.defineProperty(Wrapped.prototype, 'style', { set(v) {}, configurable: true });
            customElements.define('x-wrapped-style', Wrapped);
            const wrapped = document.createElement('x-wrapped-style');
            return [own, div.style.height, typeof wrapped.style].join(',');
            })()
            "#
        ),
        Ok("false,7px,undefined".to_string())
    );
}

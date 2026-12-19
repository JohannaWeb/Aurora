use super::blank_dom;
use crate::js_v8::V8Runtime;

#[test]
fn v8_define_rejects_invalid_and_duplicate_names() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const results = [];
            function make() {
                function C() { HTMLElement.call(this); }
                C.prototype = Object.create(HTMLElement.prototype);
                C.prototype.constructor = C;
                return C;
            }
            try { customElements.define('nohyphen', make()); results.push('no-throw'); }
            catch (e) { results.push('invalid:' + e.name); }

            const first = make();
            customElements.define('x-dup', first);
            try { customElements.define('x-dup', make()); results.push('no-throw'); }
            catch (e) { results.push('dupname:' + e.name); }

            try { customElements.define('x-other', first); results.push('no-throw'); }
            catch (e) { results.push('dupctor:' + e.name); }
            return results.join('|');
            })()
            "#
        ),
        Ok("invalid:SyntaxError|dupname:NotSupportedError|dupctor:NotSupportedError".to_string())
    );
}

#[test]
fn v8_custom_elements_get_reads_the_native_registry() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function C() { HTMLElement.call(this); }
            C.prototype = Object.create(HTMLElement.prototype);
            C.prototype.constructor = C;
            const before = customElements.get('x-lookup') === undefined;
            customElements.define('x-lookup', C);
            const after = customElements.get('x-lookup') === C;
            return 'before=' + before + ' after=' + after;
            })()
            "#
        ),
        Ok("before=true after=true".to_string())
    );
}

#[test]
fn v8_element_custom_state_tracks_upgrade() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_with_internals(
            r#"
            (() => {
            const plain = document.createElement('div');
            const before = __aurora.__aurora_ce_state_native(plain);
            const el = document.createElement('x-state-probe');
            const undef = __aurora.__aurora_ce_state_native(el);
            function C() { HTMLElement.call(this); }
            C.prototype = Object.create(HTMLElement.prototype);
            C.prototype.constructor = C;
            customElements.define('x-state-probe', C);
            document.body.appendChild(el);
            return 'div=' + before + ' pre=' + undef + ' post=' + __aurora.__aurora_ce_state_native(el);
            })()
            "#
        ),
        Ok("div=uncustomized pre=undefined post=custom".to_string())
    );
}

#[test]
fn v8_custom_element_calls_attached_when_connected_callback_missing() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function LegacyAttached() {
                HTMLElement.call(this);
            }
            LegacyAttached.prototype = Object.create(HTMLElement.prototype);
            LegacyAttached.prototype.constructor = LegacyAttached;
            LegacyAttached.prototype.attached = function() {
                this.__attached_count__ = (this.__attached_count__ || 0) + 1;
            };
            customElements.define('legacy-attached', LegacyAttached);
            const el = document.createElement('legacy-attached');
            const before = el.__attached_count__ || 0;
            document.body.appendChild(el);
            const once = el.__attached_count__;
            // Per spec the second append re-inserts (disconnect, connect) and
            // attaches again; Aurora does that only for definitions with a
            // disconnectedCallback (see mutation::enqueue_lifecycle_reactions).
            document.body.appendChild(el);
            return before + '|' + once + '|' + el.__attached_count__;
            })()
            "#
        ),
        Ok("0|1|1".to_string())
    );
}

#[test]
fn v8_custom_element_runs_before_register_and_created() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function PolymerLike() {
                HTMLElement.call(this);
            }
            PolymerLike.prototype = Object.create(HTMLElement.prototype);
            PolymerLike.prototype.constructor = PolymerLike;
            PolymerLike.prototype.beforeRegister = function() {
                this.__before_register_count__ = (this.__before_register_count__ || 0) + 1;
            };
            PolymerLike.prototype.created = function() {
                this.__created_count__ = (this.__created_count__ || 0) + 1;
            };
            customElements.define('polymer-like', PolymerLike);
            const el = document.createElement('polymer-like');
            return [el.__before_register_count__, el.__created_count__].join('|');
            })()
            "#
        ),
        Ok("1|1".to_string())
    );
}

#[test]
fn v8_custom_element_before_register_can_be_invoked_on_upgrade() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function LateBeforeRegister() {
                HTMLElement.call(this);
            }
            LateBeforeRegister.prototype = Object.create(HTMLElement.prototype);
            LateBeforeRegister.prototype.constructor = LateBeforeRegister;
            customElements.define('late-before-register', LateBeforeRegister);
            LateBeforeRegister.prototype.beforeRegister = function() {
                this.__before_register_count__ = (this.__before_register_count__ || 0) + 1;
            };
            const el = document.createElement('late-before-register');
            return String(el.__before_register_count__);
            })()
            "#
        ),
        Ok("1".to_string())
    );
}

#[test]
fn v8_preserves_registered_lifecycle_after_constructor_replaces_prototype() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                let connected = 0;
                class XProtoSwap extends HTMLElement {
                    constructor() {
                        super();
                        Object.setPrototypeOf(this, HTMLElement.prototype);
                    }
                    connectedCallback() { connected++; }
                }
                customElements.define('x-proto-swap', XProtoSwap);
                const el = document.createElement('x-proto-swap');
                document.body.appendChild(el);
                __aurora.__aurora_track_custom_element__(el);
                return [connected, typeof el.connectedCallback, el.isConnected].join('|');
            })()"#,
        ),
        Ok("1|function|true".to_string())
    );
}

#[test]
fn v8_moving_a_custom_element_disconnects_then_reconnects_it() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const log = [];
            class Full extends HTMLElement {
                connectedCallback() { log.push('connected:' + this.parentNode.id); }
                disconnectedCallback() { log.push('disconnected'); }
            }
            class ConnectOnly extends HTMLElement {
                connectedCallback() { log.push('only:' + this.parentNode.id); }
            }
            customElements.define('x-move-full', Full);
            customElements.define('x-move-only', ConnectOnly);
            const a = document.createElement('div'); a.id = 'a';
            const b = document.createElement('div'); b.id = 'b';
            const loose = document.createElement('div'); loose.id = 'loose';
            const looseChild = document.createElement('div'); looseChild.id = 'loose-child';
            loose.appendChild(looseChild);
            document.body.append(a, b);
            const el = document.createElement('x-move-full');
            a.appendChild(el);
            log.push('|');
            b.appendChild(el);
            log.push('|');
            b.removeChild(el); a.insertBefore(el, null);
            log.push('|');
            b.replaceChild(el, b.appendChild(document.createElement('span')));
            log.push('|');
            const only = document.createElement('x-move-only');
            a.appendChild(only); a.removeChild(only); b.appendChild(only);
            log.push('|');
            loose.appendChild(el); looseChild.appendChild(el);
            return log.join(' ');
        })()"#
        ),
        Ok([
            "connected:a |",
            "disconnected connected:b |",
            "disconnected connected:a |",
            "disconnected connected:b |",
            // Known gap: without a disconnectedCallback the shim's
            // once-only connect guard is never reset (see the comment in
            // mutation::enqueue_lifecycle_reactions), so no second connect.
            "only:a |",
            "disconnected",
        ]
        .join(" "))
    );
}

#[test]
fn scoped_registries_initialize_unassigned_elements_and_keep_definitions_separate() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(r#"(() => {
            const registry = new CustomElementRegistry();
            const calls = [];
            class GlobalBox extends HTMLElement {}
            class ScopedBox extends HTMLElement {
                constructor() { super(); calls.push('construct'); }
                connectedCallback() { calls.push('connect'); }
            }
            customElements.define('x-scope-box', GlobalBox);
            registry.define('x-scope-box', ScopedBox);
            const el = document.createElement('x-scope-box', {customElementRegistry: null});
            if (el.customElementRegistry !== null || el instanceof GlobalBox) return 'unassigned';
            const over = document.createElement('div');
            over.append(el);
            registry.initialize(over);
            if (!(el instanceof ScopedBox) || el.customElementRegistry !== registry) return 'initialize';
            document.body.append(over);
            const direct = document.createElement('x-scope-box', {customElementRegistry: registry});
            return [direct instanceof ScopedBox, document.createElement('x-scope-box') instanceof GlobalBox,
                calls.join(',')].join('|');
        })()"#),
        Ok("true|true|construct,connect,construct".into())
    );
}

#[test]
fn shadow_fragment_parsing_uses_its_scoped_registry() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(r#"(() => {
            const registry = new CustomElementRegistry();
            const host = document.createElement('div');
            document.body.append(host);
            const root = host.attachShadow({mode:'open', customElementRegistry: registry});
            root.innerHTML = '<x-shadow-box></x-shadow-box>';
            const el = root.firstChild;
            class Box extends HTMLElement {
                connectedCallback() { this.connected = true; }
            }
            registry.define('x-shadow-box', Box);
            return root.customElementRegistry === registry && el.customElementRegistry === registry &&
                el instanceof Box && el.connected && customElements.get('x-shadow-box') === undefined;
        })()"#),
        Ok("true".into())
    );
}

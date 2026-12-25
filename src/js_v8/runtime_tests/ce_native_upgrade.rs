use super::blank_dom;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;

/// Genuine native-first upgrade for a `class ... extends HTMLElement`
/// definition: registered directly through `__aurora_ce_define_native`,
/// bypassing `customElements.define`, so the JS shim's own eager
/// `tryUpgrade` (which normally wins the construction race — see
/// `run_upgrade_constructor`'s `wrapper_is_already_upgraded` shortcut) never
/// touches the element. This is the code path every other native-reaction
/// test in this file avoids exercising, since they all go through
/// `customElements.define`/`document.createElement`, both of which the shim
/// intercepts.
///
/// Verifies the full spec order in one pass: the constructor runs, the
/// `HTMLElement` constructor sets the instance's prototype from
/// `new.target` (so `super()` inside a `class` upgrade adopts the existing
/// element rather than minting a detached one — the fix in
/// `PatchedHTMLElement`), and only *after* construction succeeds are
/// `attributeChangedCallback` (for the attribute already present) and
/// `connectedCallback` invoked, in that order, exactly once each.
#[test]
fn v8_native_first_upgrade_constructs_class_style_element_in_spec_order() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                globalThis.__order__ = [];
                const el = document.createElement('x-native-first');
                el.setAttribute('data-x', '1');

                class C extends HTMLElement {
                    constructor() {
                        super();
                        this.__marked__ = true;
                        globalThis.__order__.push('ctor');
                    }
                    static get observedAttributes() { return ['data-x']; }
                    attributeChangedCallback(name, oldV, newV) {
                        globalThis.__order__.push('attr:' + name + ':' + oldV + '->' + newV);
                    }
                    connectedCallback() { globalThis.__order__.push('connected'); }
                }
                // Native-only definition: the JS shim's registry never
                // learns about 'x-native-first', so its own eager upgrade
                // paths (document.createElement's patch, flushPending) find
                // no definition and leave the element alone.
                __aurora.__aurora_ce_define_native('x-native-first', C);

                document.body.appendChild(el);

                return 'proto=' + (Object.getPrototypeOf(el) === C.prototype) +
                    ' marked=' + !!el.__marked__ +
                    ' state=' + __aurora.__aurora_ce_state_native(el) +
                    ' order=' + globalThis.__order__.join(',');
            })()"#,
        ),
        Ok(
            "proto=true marked=true state=custom order=ctor,attr:data-x:null->1,connected"
                .to_string()
        )
    );
}

/// The ES5-adapter shape (`function C() { HTMLElement.call(this); }`,
/// Polymer's `custom-elements-es5-adapter` pattern) must upgrade through the
/// same native construction-stack path as a `class` constructor, with no
/// special-casing. Companion to the `class`-style test above.
#[test]
fn v8_native_first_upgrade_constructs_es5_style_element_via_construction_stack() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                globalThis.__es5_order__ = [];
                const el = document.createElement('x-native-first-es5');

                function C() {
                    const self = HTMLElement.call(this) || this;
                    self.__marked__ = true;
                    globalThis.__es5_order__.push('ctor');
                    return self;
                }
                C.prototype = Object.create(HTMLElement.prototype);
                C.prototype.constructor = C;
                C.prototype.connectedCallback = function() {
                    globalThis.__es5_order__.push('connected');
                };
                __aurora.__aurora_ce_define_native('x-native-first-es5', C);

                document.body.appendChild(el);

                return 'proto=' + (Object.getPrototypeOf(el) === C.prototype) +
                    ' marked=' + !!el.__marked__ +
                    ' state=' + __aurora.__aurora_ce_state_native(el) +
                    ' order=' + globalThis.__es5_order__.join(',');
            })()"#,
        ),
        Ok("proto=true marked=true state=custom order=ctor,connected".to_string())
    );
}

/// A constructor that throws leaves the element `Failed`, per spec, and the
/// element keeps its original prototype rather than a half-adopted one —
/// without poisoning reactions queued for other elements in the same drain.
#[test]
fn v8_native_first_upgrade_marks_failed_on_throwing_constructor() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const bad = document.createElement('x-native-throws');
                const good = document.createElement('x-native-ok');

                class Bad extends HTMLElement {
                    constructor() { super(); throw new Error('nope'); }
                }
                globalThis.__good_connected__ = 0;
                class Good extends HTMLElement {
                    connectedCallback() { globalThis.__good_connected__++; }
                }
                __aurora.__aurora_ce_define_native('x-native-throws', Bad);
                __aurora.__aurora_ce_define_native('x-native-ok', Good);

                const container = document.createElement('div');
                document.body.appendChild(container);
                container.appendChild(bad);
                container.appendChild(good);

                return 'bad=' + __aurora.__aurora_ce_state_native(bad) +
                    ' good=' + __aurora.__aurora_ce_state_native(good) +
                    ' goodConnected=' + globalThis.__good_connected__;
            })()"#,
        ),
        Ok("bad=failed good=custom goodConnected=1".to_string())
    );
}

/// Stage 2: a genuinely native-constructed element must get the same Polymer
/// compensation (`created()`, `ready()`) a shim-constructed one gets from
/// `tryUpgrade` — previously `run_upgrade_constructor`'s real-construction
/// branch ran the constructor and moved straight to attribute/connect
/// reactions, calling neither. Both are legacy Polymer lifecycle hooks (not
/// part of the custom-element spec), invoked only when present on the
/// element, so this exercises `afterConstruct`/
/// `__aurora_ce_after_construct_native__` specifically.
#[test]
fn v8_native_first_upgrade_runs_polymer_created_and_ready_hooks() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                globalThis.__hooks_order__ = [];
                const el = document.createElement('x-native-polymer');

                class C extends HTMLElement {
                    constructor() { super(); globalThis.__hooks_order__.push('ctor'); }
                    created() { globalThis.__hooks_order__.push('created'); }
                    ready() { globalThis.__hooks_order__.push('ready'); }
                    connectedCallback() { globalThis.__hooks_order__.push('connected'); }
                }
                __aurora.__aurora_ce_define_native('x-native-polymer', C);

                document.body.appendChild(el);

                return globalThis.__hooks_order__.join(',');
            })()"#,
        ),
        Ok("ctor,created,ready,connected".to_string())
    );
}

/// `__aurora_ce_has_pending_connected_reaction_native` must report only
/// pending `connectedCallback` reactions, not just "some reaction queued".
/// The JS shim (`connectUpgraded`) defers to the native trampoline when this
/// returns true; a false positive from a queued disconnected/attributeChanged
/// reaction would make it wait for a trampoline call that never comes, losing
/// the connectedCallback entirely. Probe the distinction mid-drain: while the
/// first old child's disconnectedCallback runs, its sibling still has a
/// disconnected reaction queued (must NOT count) and the incoming child has a
/// connected reaction queued (must count).
#[test]
fn v8_native_pending_connected_check_ignores_non_connect_reactions() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const probe = [];
                class XPendOld extends HTMLElement {
                    disconnectedCallback() {
                        if (this.id !== 'first') return;
                        probe.push('sibling=' + __aurora.__aurora_ce_has_pending_connected_reaction_native(
                            globalThis.__pend_sibling__));
                        probe.push('incoming=' + __aurora.__aurora_ce_has_pending_connected_reaction_native(
                            globalThis.__pend_incoming__));
                        probe.push('self=' + __aurora.__aurora_ce_has_pending_connected_reaction_native(this));
                    }
                }
                let incomingConnected = 0;
                class XPendNew extends HTMLElement {
                    connectedCallback() { incomingConnected++; }
                }
                customElements.define('x-pend-old', XPendOld);
                customElements.define('x-pend-new', XPendNew);

                const container = document.createElement('div');
                document.body.appendChild(container);
                const first = document.createElement('x-pend-old');
                first.id = 'first';
                const sibling = document.createElement('x-pend-old');
                container.appendChild(first);
                container.appendChild(sibling);
                globalThis.__pend_sibling__ = sibling;
                const incoming = document.createElement('x-pend-new');
                globalThis.__pend_incoming__ = incoming;

                container.replaceChildren(incoming);
                return probe.join('|') + '|connected=' + incomingConnected;
            })()"#,
        ),
        Ok("sibling=false|incoming=true|self=false|connected=1".to_string()),
        "a queued disconnected reaction must not read as a pending connected reaction"
    );
}

/// YouTube's controller-extraction pattern: the registered class is a thin
/// shell whose prototype has no lifecycle methods, so define-time capture
/// finds nothing; the Polymer instance actually implementing the lifecycle is
/// created lazily on first access of `el.polymerController`. The native
/// insertion path must still fire connectedCallback for such elements —
/// enqueued as `Reaction::DynamicConnected` and resolved through the
/// controller at drain time, with the controller (not the shell) as `this`.
#[test]
fn v8_native_reactions_drive_polymer_controller_connected_callback() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const log = [];
                class XCtrlShell extends HTMLElement {
                    constructor() {
                        super();
                        const shell = this;
                        let ctrl = null;
                        Object.defineProperty(this, 'polymerController', {
                            configurable: true,
                            get() {
                                if (!ctrl) {
                                    ctrl = {
                                        hostElement: shell,
                                        connectedCallback() {
                                            log.push('connected host=' + this.hostElement.localName +
                                                ' this-is-ctrl=' + (this !== shell));
                                        }
                                    };
                                }
                                return ctrl;
                            }
                        });
                    }
                }
                customElements.define('x-ctrl-shell', XCtrlShell);
                const el = document.createElement('x-ctrl-shell');
                document.body.appendChild(el);
                return log.join('|');
            })()"#,
        ),
        Ok("connected host=x-ctrl-shell this-is-ctrl=true".to_string()),
        "native drain must resolve connectedCallback through polymerController"
    );
}

#[test]
fn v8_never_connected_custom_element_stops_retrying() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .eval_with_internals(
            r#"
            globalThis.connected = 0;
            customElements.define('x-never-connected', class extends HTMLElement {
                connectedCallback() { connected++; }
            });
            globalThis.el = document.createElement('x-never-connected');
            __aurora.__aurora_track_custom_element__(el);
            "#,
        )
        .unwrap();
    let mut now = crate::clock::now();
    for _ in 0..20 {
        now += std::time::Duration::from_millis(100);
        runtime.tick(now);
    }
    assert_eq!(runtime.next_deadline(), None, "no retry is left scheduled");
    assert_eq!(
        runtime.eval_to_string("document.body.appendChild(el); String(connected)"),
        Ok("1".to_string()),
        "a real insertion still connects it"
    );
}

#[test]
fn v8_custom_element_connects_only_after_append() {
    // Creating an element must not stamp it either: YouTube's watch page looks
    // for its player's container as soon as it is connected, and finds none if
    // the page was stamped before.
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const calls = [];
            class LateConnect extends HTMLElement {
                ready() {
                    calls.push('ready:' + this.isConnected);
                }
                connectedCallback() {
                    calls.push('connected:' + this.isConnected);
                }
            }
            customElements.define('late-connect', LateConnect);
            const el = document.createElement('late-connect');
            const before = calls.join(',');
            document.body.appendChild(el);
            return before + '|' + calls.join(',');
            })()
            "#
        ),
        Ok("|ready:true,connected:true".to_string())
    );
}

        (function() {
            var registry = {};
            var pending = Object.create(null);
            var domModules = Object.create(null);
            var patchedCreateElement = false;
            var originalCreateElement = null;
            var hasOwn = Object.prototype.hasOwnProperty;
            var suppressTrackedConnect = 0;
            // Nonzero while flushDeferredStampedUpgrades runs; see afterConstruct.
            var flushingStampedUpgrades = 0;
            var deferredStampedUpgrades = [];
            var trackedCustomElements = [];
            var stampTraceIds = typeof WeakMap === 'function' ? new WeakMap() : null;
            var nextStampTraceId = 1;
            var stampTemplateSnapshots = typeof WeakMap === 'function' ? new WeakMap() : null;
            function makeStampSnapshotInert(fragment) {
                if (!fragment) return;
                ['__aurora_fragment_owner__', '__aurora_fragment_creation_stack__',
                    '__aurora_fragment_trace_id__'].forEach(function(key) {
                    try { delete fragment[key]; } catch (e) {}
                });
            }
            function stampTraceId(value) {
                if (!value || (typeof value !== 'object' && typeof value !== 'function')) return '-';
                if (!stampTraceIds) return '?';
                var id = stampTraceIds.get(value);
                if (!id) { id = nextStampTraceId++; stampTraceIds.set(value, id); }
                return String(id);
            }
            var activeLifecycleHost = null;
            var fragmentTraceCounter = 0;
            // Genuine Object.prototype methods that prop bags may legitimately
            // expose; everything else inherited-and-callable (our fallback
            // `style`/`__shady_*` shims) is treated as a stray signal value.
            var BUILTIN_OBJECT_METHODS = {
                hasOwnProperty: true, isPrototypeOf: true, propertyIsEnumerable: true,
                toLocaleString: true, toString: true, valueOf: true, constructor: true
            };

            (function installShadyEventFallbacks() {
                function defineFallback(name, fn) {
                    if (Object.prototype[name]) return;
                    try {
                        Object.defineProperty(Object.prototype, name, {
                            value: fn,
                            configurable: true,
                            writable: true
                        });
                    } catch (e) {}
                }
                defineFallback('__shady_addEventListener', function(){});
                defineFallback('__shady_removeEventListener', function(){});
                defineFallback('__shady_dispatchEvent', function(){ return true; });
            })();

            // Native construction-stack semantics for HTMLElement. ES5
            // bundles (YouTube kevlar) wrap HTMLElement with Polymer's
            // custom-elements-es5-adapter, whose constructors run
            // `Reflect.construct(HTMLElement, [], this.constructor)`. That
            // call must return the element currently being upgraded, and a
            // direct `new MyElement()` must produce a real DOM element with
            // the subclass prototype — not a plain object.
            var upgradeStack = [];
            (function patchHTMLElementForUpgrades() {
                function constructHTMLElement(ctor, constructCall) {
                    ctor = (typeof ctor === 'function' ? ctor : null) ||
                        (this && this.constructor);
                    // The element being upgraded comes from the native
                    // construction stack (js_v8/custom_elements.rs), so
                    // `super()` inside an upgrade adopts it rather than
                    // allocating a new element. The HTMLElement constructor is
                    // specified to set the new instance's prototype from
                    // new.target, so do that here too — the native side only
                    // hands back the plain element it already had a wrapper
                    // for, it does not know about `ctor.prototype`.
                    if (typeof globalThis.__aurora_ce_construction_stack_top_native === 'function') {
                        var adopting = globalThis.__aurora_ce_construction_stack_top_native();
                        if (adopting) {
                            if (ctor && ctor.prototype) {
                                try { Object.setPrototypeOf(adopting, ctor.prototype); } catch (e) {}
                            }
                            return adopting;
                        }
                    }
                    if (upgradeStack.length) {
                        return upgradeStack[upgradeStack.length - 1];
                    }
                    var definition = ctor && ctor.__aurora_ce_definition__;
                    if (definition && definition.name) {
                        ensureCreateElementPatch();
                        if (originalCreateElement) {
                            var el = originalCreateElement(definition.name);
                            try { Object.setPrototypeOf(el, ctor.prototype); } catch (e) {}
                            el.__ce_upgraded__ = true;
                            attachDefinitionMetadata(el, definition);
                            ceLog('construct-via-new', el, 'ctor=' + ceCtorTag(ctor) +
                                ' chain=' + ceChain(Object.getPrototypeOf(el)));
                            return el;
                        }
                    }
                    if (constructCall) {
                        return this && typeof this === 'object'
                            ? this
                            : Object.create((ctor && ctor.prototype) || HTMLElement.prototype);
                    }
                    // Plain `HTMLElement.call(this)` outside an upgrade:
                    // behave like the previous native (return undefined so
                    // `... || this` keeps the caller's element).
                    return undefined;
                }
                globalThis.__aurora_construct_html_element__ = constructHTMLElement;
            })();
            function trace(msg) {
                console.log('[yt-life] ' + msg);
            }
            function shouldTraceName(name) {
                return !!globalThis.__aurora_debug_youtube__ && debugProbeName(name);
            }
            function shouldSuppressLifecycle(name) {
                return name === 'snackbar-container' || name === 'yt-ephemeral-actions';
            }
            function traceError(where, error) {
                var message = error && (error.name || 'Error') + ': ' + (error.message || '');
                var stack = error && error.stack ? ('\n' + error.stack) : '';
                console.log('[yt-life] ERROR ' + where + ': ' + (message || String(error)) + stack);
            }

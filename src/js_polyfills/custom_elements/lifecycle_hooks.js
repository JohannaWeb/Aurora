            function normalizeAttributedStringProps(el) {
                if (!el || el.localName !== 'yt-attributed-string') return;
                // Only before the component sets up its props. Afterwards
                // `rawProps` *is* `componentProps` and its functions are the
                // component's own signal getters: resolving them to plain
                // values makes the next render apply e.g. `style: undefined`
                // straight to the host (`host.style.cssText = ''`), which
                // throws because the component's `style` prop accessor has
                // no getter — and aborts yt-formatted-string text rendering.
                if (el.hasRendered || el.componentProps) return;
                var props = [
                    'ariaHidden', 'ariaLabel', 'ellipsisTruncate', 'isOverlay',
                    'linkInheritColor', 'noEndpoints', 'noStyleRuns', 'noLinkColor',
                    'noPreWrap', 'noWrap', 'skipOnClick', 'userInput', 'headerRuns',
                    'isHeadline', 'data', 'id', 'className', 'hidden', 'style'
                ];
                var raw = el.rawProps && typeof el.rawProps === 'object' ? el.rawProps : null;
                for (var i = 0; i < props.length; i++) {
                    var prop = props[i];
                    var value;
                    var hasValue = false;
                    if (raw && hasOwn.call(raw, prop)) {
                        value = raw[prop];
                        hasValue = true;
                    } else {
                        try {
                            value = el[prop];
                            hasValue = true;
                        } catch (e) {}
                    }
                    if (!hasValue || typeof value !== 'function') continue;
                    for (var depth = 0; depth < 4 && typeof value === 'function'; depth++) {
                        try { value = value.call(el); } catch (e) { value = undefined; }
                    }
                    if (typeof value === 'function') value = undefined;
                    if (!raw) {
                        raw = {};
                        try { el.rawProps = raw; } catch (e) {}
                    }
                    if (raw) raw[prop] = value;
                }
            }

            function invokeBeforeRegister(ctor, name) {
                if (!ctor || ctor.__aurora_before_register_called__) return;
                var target = ctor.prototype || ctor;
                var fn = target && typeof target.beforeRegister === 'function'
                    ? target.beforeRegister
                    : typeof ctor.beforeRegister === 'function'
                        ? ctor.beforeRegister
                        : null;
                if (!fn) return;
                try {
                    Object.defineProperty(ctor, '__aurora_before_register_called__', {
                        value: true,
                        configurable: true
                    });
                } catch (e) {
                    ctor.__aurora_before_register_called__ = true;
                }
                try {
                    fn.call(target);
                } catch (e) {
                    traceError('beforeRegister ' + name, e);
                }
            }

            function maybeCallCreated(el, name) {
                if (!el || el.__ce_created__ || typeof el.created !== 'function') return;
                el.__ce_created__ = true;
                if (shouldTraceName(name)) trace('created ' + name);
                try {
                    el.created();
                } catch (e) {
                    traceError('created ' + name, e);
                }
            }

            // Everything a constructor's caller must do once construction has
            // finished, regardless of which side ran the constructor: restore
            // any lifecycle methods an ES5 adapter's prototype swap dropped,
            // attach `__aurora_ce_definition__`/`__aurora_ce_name__`/
            // `__aurora_ce_ctor__`, wrap the property-effects methods for
            // tracing, and run `created()`/`ready()`. Shared by `tryUpgrade`
            // (the shim's own construction) and
            // `__aurora_ce_after_construct_native__` (native construction —
            // see js_v8/custom_elements.rs's `run_upgrade_constructor`), so a
            // natively-upgraded element gets the same Polymer compensation a
            // shim-upgraded one does. Every step here is independently
            // idempotent, so calling this twice for the same element (once
            // from each side, in the case `run_upgrade_constructor` finds the
            // shim already got there first) is a safe no-op the second time.
            //
            // `ctor` is optional: when known (native always knows it — it has
            // the definition in hand) it registers/refreshes the shim's
            // definition metadata even for a name the shim's own
            // `customElements.define` never saw, so a purely natively-defined
            // element still gets `attachDefinitionMetadata`. When omitted,
            // falls back to whatever the shim's own registry already has.
            function afterConstruct(el, name, ctor) {
                var definition = ctor ? ensureDefinitionMetadata(name, ctor) : getDefinition(name);
                var definitionCtor = definition && definition.ctor;
                if (definitionCtor) {
                    var registeredLifecycle = {};
                    ['connectedCallback', 'disconnectedCallback', 'adoptedCallback', 'attributeChangedCallback']
                        .forEach(function(key) {
                            try {
                                var fn = definitionCtor.prototype && definitionCtor.prototype[key];
                                if (typeof fn === 'function') registeredLifecycle[key] = fn;
                            } catch (e) {}
                        });
                    // ES5 adapters and proxy constructors can replace the
                    // instance prototype during `super()`. The registered
                    // definition remains the lifecycle authority; preserve
                    // callbacks that were present on it but disappeared
                    // during construction.
                    Object.keys(registeredLifecycle).forEach(function(key) {
                        try {
                            if (typeof el[key] !== 'function') {
                                Object.defineProperty(el, key, {
                                    value: registeredLifecycle[key],
                                    configurable: true,
                                    writable: true
                                });
                            }
                        } catch (e) {}
                    });
                }
                if (definition) attachDefinitionMetadata(el, definition);
                ceWrapPropMethods(el, name);
                ceLog('post-construct', el, 'instChain=' + ceChain(Object.getPrototypeOf(el)) +
                    ' own=' + ceOwnStamp(el) +
                    ' connectedType=' + typeof el.connectedCallback + ' ' + ceContent(el));
                maybeCallCreated(el, name);
                // Polymer stamps in ready(), which in a browser waits for
                // connection. Readying an element inside a detached fragment
                // stamps its template into a clone that a template engine is
                // still walking by child index (YouTube's PolySi `importNode`
                // + `cNo`), so leave those to the connect path, which readies
                // them first. Other disconnected elements, and children of a
                // Polymer stamp that has finished indexing, keep the eager
                // ready they rely on.
                if (flushingStampedUpgrades || isActuallyConnected(el) || !inDetachedFragment(el)) {
                    readyUpgraded(el, name);
                }
            }

            function inDetachedFragment(el) {
                var node = el, top = el;
                try {
                    for (var i = 0; node && i < 10000; i++) {
                        top = node;
                        node = node.parentNode;
                    }
                    return !!top && top !== el && top.nodeType === 11 && !top.host;
                } catch (e) {
                    return false;
                }
            }

            // ── installRichGridFallback removed ──
            // Was ~500 lines of YouTube-specific debug scaffolding that synthesized
            // fake placeholder content. Removed per teardown §5: it masked real
            // rendering failures and produced misleading output.

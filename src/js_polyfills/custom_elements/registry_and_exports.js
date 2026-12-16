            function rememberPending(el) {
                if (!el || el.nodeType !== 1) return;
                var name = el.localName || (el.tagName ? el.tagName.toLowerCase() : '');
                if (!shouldTrack(name)) return;
                trackCustomElement(el);
                if (getDefinition(name)) {
                    // Template stamping exposes detached clones through childNodes
                    // while Polymer is still building its node-info table. Wait
                    // until the outer stamp returns before running constructors or
                    // ready(), then wait until the microtask checkpoint to connect:
                    // the caller still needs to insert the returned fragment.
                    if (suppressTrackedConnect) deferStampedUpgrade(el);
                    else tryUpgrade(el, true);
                    return;
                }
                if (!pending[name]) pending[name] = [];
                pending[name].push(el);
            }

            function deferStampedUpgrade(el) {
                if (!el || el.__aurora_stamp_upgrade_deferred__) return;
                try {
                    Object.defineProperty(el, '__aurora_stamp_upgrade_deferred__', {
                        value: true,
                        configurable: true,
                        writable: true
                    });
                } catch (e) {
                    el.__aurora_stamp_upgrade_deferred__ = true;
                }
                deferredStampedUpgrades.push(el);
            }

            function flushDeferredStampedUpgrades() {
                if (suppressTrackedConnect || !deferredStampedUpgrades.length) return;
                var list = deferredStampedUpgrades;
                deferredStampedUpgrades = [];
                // Polymer has finished indexing this stamp, so its children
                // may ready (and stamp) now; see afterConstruct.
                flushingStampedUpgrades++;
                try {
                    for (var i = 0; i < list.length; i++) {
                        var el = list[i];
                        try { el.__aurora_stamp_upgrade_deferred__ = false; } catch (e) {}
                        try { tryUpgrade(el, false); } catch (e) {}
                    }
                } finally {
                    flushingStampedUpgrades--;
                }
                var connect = function() {
                    for (var j = 0; j < list.length; j++) {
                        try { tryUpgrade(list[j], true); } catch (e) {}
                    }
                };
                if (typeof queueMicrotask === 'function') queueMicrotask(connect);
                else setTimeout(connect, 0);
            }

            function flushPending(name) {
                var list = pending[name];
                if (!list || !list.length) return;
                pending[name] = [];
                for (var i = 0; i < list.length; i++) {
                    if (suppressTrackedConnect) deferStampedUpgrade(list[i]);
                    else tryUpgrade(list[i], true);
                }
            }

            function primeTree(root) {
                if (!root) return;
                rememberPending(root);
                if (typeof root.querySelectorAll === 'function') {
                    var all = root.querySelectorAll('*');
                    for (var i = 0; i < all.length; i++) { rememberPending(all[i]); }
                }
            }

            function upgradeTree(root) {
                if (!root) return;
                try {
                    primeTree(root);
                    var all = null;
                    if (typeof __aurora.__aurora_ce_upgrade_candidates_native === 'function') {
                        all = __aurora.__aurora_ce_upgrade_candidates_native(root);
                    } else if (typeof root.querySelectorAll === 'function') {
                        all = root.querySelectorAll('*');
                    }
                    if (all && typeof all.length === 'number') {
                        for (var i = 0; i < all.length; i++) { tryUpgrade(all[i], true); }
                    }
                } catch (e) {}
            }

            // Newly created elements (`document.createElement('ytd-app')`)
            // need upgrading too — patch it in lazily once `document` exists
            // (it doesn't yet at globals-install time).
            function ensureCreateElementPatch() {
                if (patchedCreateElement) return;
                if (typeof Document === 'undefined' || typeof Document.prototype.createElement !== 'function') return;
                patchedCreateElement = true;
                var native = Document.prototype.createElement;
                originalCreateElement = function(tagName, options) {
                    return native.call(document, tagName, options);
                };
                // Patched on the prototype, keeping the native name and
                // length, so documents carry no own createElement.
                Document.prototype.createElement = function createElement(tagName) {
                    var options = arguments[1];
                    var el = native.call(this, tagName, options);
                    if (String(tagName).indexOf('-') >= 0 && shouldTraceName(String(tagName))) trace('createElement ' + tagName);
                    rememberPending(el);
                    tryUpgrade(el, false);
                    return el;
                };
            }

            globalThis.customElements = {
                define: function(name, ctor, opts) {
                // Validation and registration are native. Errors propagate to
                // the caller unchanged, which is what makes Rust the registry
                // of record rather than a mirror.
                if (typeof __aurora.__aurora_ce_define_native === 'function') {
                    __aurora.__aurora_ce_define_native(name, ctor);
                }
                if (shouldTraceName(name)) trace('define ' + name);
                ceLogName('define', name, 'defineCtor=' + ceCtorTag(ctor) +
                    ' ctorChain=' + ceChain(ctor && ctor.prototype) +
                    ' connectedType=' + (function() {
                        try { return typeof (ctor && ctor.prototype && ctor.prototype.connectedCallback); }
                        catch (e) { return 'threw'; }
                    })());
                var definition = ensureDefinitionMetadata(name, ctor);
                attachDefinitionMetadata(ctor, definition);
                invokeBeforeRegister(ctor, name);
                if (name.indexOf('-') >= 0) {
                    installTemplateAccessor(name, ctor);
                }
                probeCustomElementState(name, null, ctor);
                flushPending(name);
            },
                get: function(name) {
                    if (typeof __aurora.__aurora_ce_get_native === 'function') {
                        return __aurora.__aurora_ce_get_native(name);
                    }
                    var definition = getDefinition(name);
                    return definition ? definition.ctor : undefined;
                },
                whenDefined: function(name) {
                    if (typeof __aurora.__aurora_ce_when_defined_native === 'function') {
                        return __aurora.__aurora_ce_when_defined_native(name);
                    }
                    var definition = getDefinition(name);
                    return definition
                        ? Promise.resolve(definition.ctor)
                        : new Promise(function() {});
                },
                upgrade: function(root) {
                    if (__aurora.__aurora_debug_youtube__) trace('customElements.upgrade');
                    upgradeTree(root);
                },
                __aurora_track_custom_element__: function(el) { rememberPending(el); }
            };

            // Wire on-* event handler attributes in the stamped subtree to
            // instance methods on the host element. Runs once after ready().
            function wireEventHandlers(el) {
                if (!el || el.__aurora_events_wired__) return;
                try {
                    Object.defineProperty(el, '__aurora_events_wired__', { value: true, configurable: true });
                } catch (e) { el.__aurora_events_wired__ = true; }
                var root;
                try { root = el.root || el.shadowRoot || el.__shady_shadowRoot || el; } catch (e) { root = el; }
                function wireNode(node, depth) {
                    if (!node || depth > 30) return;
                    var nt; try { nt = node.nodeType; } catch (e) { return; }
                    if (nt !== 1) return;
                    var attrs; try { attrs = node.attributes; } catch (e) {}
                    if (attrs) {
                        for (var ai = 0; ai < attrs.length; ai++) {
                            try {
                                var aname = attrs[ai].name;
                                if (aname.indexOf('on-') !== 0) continue;
                                var eventName = aname.slice(3);
                                var raw = attrs[ai].value.replace(/^\[\[|\]\]$|^\{\{|\}\}$/g, '').trim();
                                if (!raw) continue;
                                (function(n, ev, mn) {
                                    n.addEventListener(ev, function(e) {
                                        var fn = el[mn];
                                        if (typeof fn === 'function') try { fn.call(el, e); } catch (ex) {}
                                    });
                                })(node, eventName, raw);
                            } catch (e) {}
                        }
                    }
                    var wc; try { wc = node.firstChild; } catch (e) {}
                    while (wc) { wireNode(wc, depth + 1); try { wc = wc.nextSibling; } catch (e) { break; } }
                }
                var sc; try { sc = root.firstChild; } catch (e) {}
                while (sc) { wireNode(sc, 0); try { sc = sc.nextSibling; } catch (e) { break; } }
            }

            __aurora.__aurora_init_custom_elements__ = function() { ensureCreateElementPatch(); };
            __aurora.__aurora_track_custom_element__ = function(el) { rememberPending(el); };
            // Native connectedCallback reactions (AURORA_NATIVE_CE_REACTIONS)
            // fire through this trampoline instead of calling the raw
            // prototype method directly, so an element that becomes connected
            // via the native insertion path still gets the same orchestration
            // (readyUpgraded/ready(), rebuildPolymerIdMap, the ytd-app
            // enable/stamp special case, activeLifecycleHost tracking) as one
            // connected via the JS upgrade path. By the time this runs, the
            // native reaction queue entry that triggered it has already been
            // consumed, so connectUpgraded's own pending-reaction check
            // correctly sees nothing queued for `this` and calls the real
            // connectedCallback.
            __aurora.__aurora_ce_native_connect_trampoline__ = function() {
                var name = this.localName || (this.tagName ? this.tagName.toLowerCase() : '');
                connectUpgraded(this, name, true);
            };
            // Native construction's counterpart to the trampoline above: run
            // once a natively-run constructor succeeds (see
            // `run_upgrade_constructor`), so an element native constructed
            // gets the same `afterConstruct` compensation (ready(), id-map
            // hooks, created(), lifecycle-method preservation) a
            // shim-constructed one does via `tryUpgrade`. `ctor` is passed in
            // because native may be upgrading a name the shim's own
            // `customElements.define` never ran for.
            __aurora.__aurora_ce_after_construct_native__ = function(ctor) {
                var name = this.localName || (this.tagName ? this.tagName.toLowerCase() : '');
                afterConstruct(this, name, ctor);
            };
            __aurora.__aurora_track_fragment__ = function(fragment) {
                try { if (!fragment || fragment.nodeType !== 11) return fragment; }
                catch (e) { return fragment; }
                if (ceOn()) {
                    try {
                        if (!fragment.__aurora_fragment_trace_id__) {
                            Object.defineProperty(fragment, '__aurora_fragment_trace_id__', {
                                value: ++fragmentTraceCounter,
                                configurable: true
                            });
                            Object.defineProperty(fragment, '__aurora_fragment_creation_stack__', {
                                value: new Error('fragment-created').stack || '',
                                configurable: true
                            });
                        }
                    } catch (e) {}
                }
                var owner = upgradeStack.length
                    ? upgradeStack[upgradeStack.length - 1]
                    : activeLifecycleHost;
                try { if (fragment && fragment.__aurora_template_content__) owner = null; } catch (e) {}
                if (fragment && owner) {
                    try {
                        Object.defineProperty(fragment, '__aurora_fragment_owner__', {
                            value: owner,
                            configurable: true
                        });
                    } catch (e) { fragment.__aurora_fragment_owner__ = owner; }
                }
                return fragment;
            };
        })();

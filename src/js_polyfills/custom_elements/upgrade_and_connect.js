            // Upgrade: schedule construction of the plain stub element
            // against its registered definition, then fire connectedCallback.
            //
            // Construction itself — prototype assignment, ES5-adapter vs.
            // class-style replay, and the afterConstruct Polymer compensation
            // — is entirely native now (js_v8/custom_elements.rs's
            // run_upgrade_constructor, reached via
            // __aurora_ce_upgrade_now_native__). This function's job is
            // everything AROUND that: recognizing an already-upgraded element,
            // the debug tracing, and driving connectUpgraded — the scheduling
            // this function's callers do (rememberPending's pending-definition
            // tracking, deferStampedUpgrade's during-stamping deferral,
            // ensureCreateElementPatch, the connect-retry ladder in
            // connectUpgraded) still matters and is untouched.
            function tryUpgrade(el, connect) {
                if (!el || el.nodeType !== 1) return;
                var name = el.localName || (el.tagName ? el.tagName.toLowerCase() : '');
                if (el.__ce_upgraded__) {
                    connectUpgraded(el, name, connect);
                    return;
                }
                // beforeRegister must run before construction, and — unlike
                // afterConstruct — cannot simply be re-run natively after the
                // fact each time: it is a class-level hook invoked with
                // ctor.prototype as `this` (see invokeBeforeRegister), so
                // running it late is fine, but skipping it here would mean
                // never running it at all for a `beforeRegister` attached to
                // the prototype after `define()` already ran (define() also
                // calls this, but its own idempotency guard means whichever
                // call happens first — define-time or upgrade-time — is the
                // one that finds `beforeRegister` if it was added in between).
                var definitionForBeforeRegister = getDefinition(name);
                if (definitionForBeforeRegister && definitionForBeforeRegister.ctor) {
                    invokeBeforeRegister(definitionForBeforeRegister.ctor, name);
                }
                if (shouldTraceName(name)) trace('upgrade ' + name + ' connect=' + (connect !== false));
                // __aurora_track_fragment__'s ownership heuristic falls back to
                // activeLifecycleHost when upgradeStack is empty (construction
                // no longer pushes onto it); set it for the duration of native
                // construction so a fragment the constructor creates still
                // attributes to this element.
                var previousHost = activeLifecycleHost;
                activeLifecycleHost = el;
                var upgraded = false;
                try {
                    if (typeof __aurora.__aurora_ce_upgrade_now_native__ === 'function') {
                        upgraded = !!__aurora.__aurora_ce_upgrade_now_native__(el);
                    }
                } catch (e) {
                    traceError('constructor ' + name, e);
                } finally {
                    activeLifecycleHost = previousHost;
                }
                // `false` here means either there is no definition for `name`,
                // or (the common case, once native's own insertion-time path
                // has already constructed this element — e.g. it reached
                // native before this call did) it is already resolved.
                // Either way there is nothing left for this call to do:
                // native's insertion-time path independently guarantees
                // connectedCallback delivery for an already-resolved element
                // that becomes connected, via the same trampoline
                // connectUpgraded below is reached through.
                if (upgraded) el.__ce_upgraded__ = true;
                if (!el.__ce_upgraded__) return;
                ceLog('post-construct-native', el, 'chain=' + ceChain(Object.getPrototypeOf(el)) +
                    ' connectedType=' + typeof el.connectedCallback + ' ' + ceContent(el));
                connectUpgraded(el, name, connect);
                if (name === 'dom-module') {
                    registerDomModule(el);
                }
                var definition = getDefinition(name);
                probeCustomElementState(name, el, definition && definition.ctor);
            }

            function readyUpgraded(el, name) {
                if (!el) return;
                installPolymerIdMapHooks(el);
                // YouTube registers thin custom-element shells whose ready()
                // delegates to a separate Polymer controller. The raw controller
                // lives on `inst`; `polymerController` is commonly a public proxy
                // that hides private methods such as _stampTemplate. Hook both.
                var polymerInstance = null;
                try { polymerInstance = el.inst || null; } catch (e) {}
                if (polymerInstance && polymerInstance !== el) {
                    installPolymerIdMapHooks(polymerInstance);
                }
                var polymerController = null;
                try { polymerController = el.polymerController || null; } catch (e) {}
                if (polymerController && polymerController !== el &&
                    polymerController !== polymerInstance) {
                    installPolymerIdMapHooks(polymerController);
                }
                // Controller-extracted shells often have no host-level ready()
                // at all. They still need their controller's stamp wrapper before
                // native or ShadyDOM connection delivers the controller callback.
                if (el.__ce_ready__ || typeof el.ready !== 'function') return;
                el.__ce_ready__ = true;
                if (shouldTraceName(name)) trace('ready ' + name);
                installInstanceTemplateIdAccessors(el, el.__aurora_ce_ctor__ || el.constructor);
                rebuildPolymerIdMap(el);
                var previousHost = activeLifecycleHost;
                activeLifecycleHost = el;
                try {
                    // Enable Polymer's data system through its own lifecycle:
                    // it calls ready() and records that the template was stamped.
                    if (el.__dataEnabled === false &&
                        typeof el._enableProperties === 'function' &&
                        !shouldSuppressLifecycle(name)) {
                        el._enableProperties();
                    } else {
                        el.ready();
                    }
                } catch (error) {
                    if (__aurora.__aurora_debug_youtube__ || ceOn()) {
                        traceError('ready ' + name, error);
                        if (globalThis.__AURORA_TRACE_STAMP__) {
                            try {
                                var info = el.__templateInfo;
                                var chain = [];
                                for (var depth = 0; info && depth < 40; depth++, info = info.firstChild) {
                                    chain.push(depth + ':nodes=' + (info.nodeList && info.nodeList.length) +
                                        '/info=' + (info.nodeInfoList && info.nodeInfoList.length));
                                }
                                trace('template-info ' + name + ' ' + chain.join(' | '));
                            } catch (infoError) { traceError('template-info ' + name, infoError); }
                        }
                    }
                    throw error;
                } finally {
                    activeLifecycleHost = previousHost;
                }
                rebuildPolymerIdMap(el);
                installBindingHooks(el);
                wireEventHandlers(el);
            }

            function connectUpgraded(el, name, connect, retrying) {
                ceLog('connect-enter', el, 'connect=' + connect +
                    ' isConnected=' + (function() { try { return isActuallyConnected(el); } catch (e) { return 'threw'; } })() +
                    ' retry=' + (el.__ce_connect_retry__ || 0) + ' failed=' + !!el.__ce_connect_failed__);
                if (connect === false) return;
                try {
                    if (el.__ce_connect_failed__) return;
                    var connectedNow = isActuallyConnected(el);
                    if (!connectedNow) {
                        ceLog('connect-bail-disconnected', el, 'retry=' + (el.__ce_connect_retry__ || 0) +
                            ' ancestry=' + ceAncestry(el) + ' owners=' + ceOwnerHints(el));
                        // A few more tries, then leave it: a later insertion
                        // connects it through the native reaction anyway.
                        var tries = retrying ? el.__ce_connect_retry__ : 0;
                        if (tries < 5 && (retrying || !el.__ce_connect_retry_pending__)) {
                            el.__ce_connect_retry__ = tries + 1;
                            el.__ce_connect_retry_pending__ = true;
                            setTimeout(function() {
                                el.__ce_connect_retry_pending__ = false;
                                try { connectUpgraded(el, name, true, true); } catch (e) {}
                            }, tries < 2 ? 0 : 50);
                        }
                        return;
                    }
                    readyUpgraded(el, name);
                    if (!el.__ce_connected__) {
                        // When native CE reactions are on AND the native
                        // insertion path actually enqueued a reaction for this
                        // element (a real appendChild/insertBefore etc.), it
                        // will re-enter this function (via
                        // __aurora_ce_native_connect_trampoline__) when the
                        // current [CEReactions] boundary drains — defer ALL of
                        // this block's side effects (including
                        // connectedCallback itself) to that call so it isn't
                        // done twice. By the time native fires, the queue
                        // entry is already consumed, so this check then comes
                        // back false and the block below runs for real. But
                        // upgrades that never went through a native mutation
                        // call (e.g. Aurora's detached ShadyDOM-fragment
                        // composition) have nothing queued, so this call
                        // proceeds immediately, same as before native
                        // reactions existed.
                        var nativeReactionPending = __aurora.__aurora_native_ce_reactions__ &&
                            typeof __aurora.__aurora_ce_has_pending_connected_reaction_native === 'function' &&
                            __aurora.__aurora_ce_has_pending_connected_reaction_native(el);
                        if (nativeReactionPending) return;
                        installPolymerIdMapHooks(el);
                        rebuildPolymerIdMap(el);
                        normalizeAttributedStringProps(el);
                        if (shouldSuppressLifecycle(name)) {
                            if (shouldTraceName(name)) trace('suppress lifecycle ' + name);
                            el.__ce_connected__ = true;
                            rebuildPolymerIdMap(el);
                            return;
                        }
                        // If the constructor called _initializeProperties (which sets
                        // __dataEnabled = false) but nothing has called _enableProperties
                        // yet, do it now. Polymer normally calls it from inside
                        // connectedCallback, but if that path is broken the data system
                        // stays dark and _propertiesChanged / observers never fire.
                        if (el.__dataEnabled === false && typeof el._enableProperties === 'function') {
                            try { el._enableProperties(); } catch (e) {}
                        }
                        if (typeof el.connectedCallback === 'function') {
                            if (shouldTraceName(name)) trace('connectedCallback ' + name);
                            ceLog('pre-connectedCallback', el, 'chain=' + ceChain(Object.getPrototypeOf(el)) +
                                ' own=' + ceOwnStamp(el) + ' ' + ceContent(el));
                            var previousHost = activeLifecycleHost;
                            activeLifecycleHost = el;
                            try { el.connectedCallback(); }
                            finally { activeLifecycleHost = previousHost; }
                            ceLog('post-connectedCallback', el, 'chain=' + ceChain(Object.getPrototypeOf(el)) +
                                ' own=' + ceOwnStamp(el) + ' ' + ceContent(el));
                        } else if (typeof el.attached === 'function') {
                            if (shouldTraceName(name)) trace('attached ' + name);
                            el.attached();
                        } else {
                            el.__ce_connected__ = true;
                            return;
                        }
                        el.__ce_connected__ = true;
                        rebuildPolymerIdMap(el);
                    }
                } catch (e) {
                    try {
                        el.__ce_connect_failed__ = true;
                    } catch (e0) {}
                    traceError('connectedCallback ' + name, e);
                    __aurora.__aurora_report__(e);
                    if (__aurora.__aurora_debug_youtube__ && name === 'ytd-app') {
                        try {
                            trace('post-error $ type=' + typeof el.$ + ' keys=' + (el.$ ? Object.keys(el.$).join(',') : 'n/a'));
                            var gv = el.$ && el.$.guide;
                            trace('post-error $.guide=' + (gv ? (gv.tagName || typeof gv) : String(gv)));
                            trace('post-error root===shadowRoot=' + (el.root === el.shadowRoot) +
                                ' root type=' + typeof el.root);
                            var sr = el.shadowRoot;
                            trace('post-error shadowRoot childNodes=' + (sr && sr.childNodes ? sr.childNodes.length : 'n/a'));
                            var g = sr && typeof sr.querySelector === 'function' ? sr.querySelector('#guide') : null;
                            trace('post-error shadowRoot.querySelector(#guide)=' + (g ? (g.tagName || 'found') : String(g)));
                            trace('post-error _template type=' + typeof el._template +
                                ' typeof _stampTemplate=' + typeof el._stampTemplate);
                        } catch (e2) { traceError('post-error probe', e2); }
                    }
                }
            }

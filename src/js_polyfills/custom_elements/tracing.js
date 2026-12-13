            // ── Custom-element lifecycle tracer ─────────────────────────────────
            // A serious JS-compatibility instrumentation layer for the YouTube/Polymer
            // bootstrap. Gated behind `globalThis.__aurora_ce_trace__` (set from the
            // AURORA_TRACE_CE env var) so it is a cheap no-op in normal runs. An optional
            // `__aurora_ce_trace_filter__` (array of name substrings, from
            // AURORA_TRACE_CE_FILTER) narrows output to specific elements.
            //
            // Emits `[ce] <phase> <name>#<instanceId> <extra>` lines that let you diff the
            // full lifecycle of a rendering element (e.g. ytd-app) against a broken one
            // (e.g. ytd-topbar-logo-renderer): which ctor `define` received vs. which ctor
            // upgrade used, the instance prototype chain right after construction vs. after
            // connectedCallback, whether props/protos are patched post-construction, and
            // whether children/shadow/template appear before or after the property system
            // is enabled.
            var ceTraceCounter = 0;
            var ceCtorCounter = 0;
            var CE_STAMP_KEYS = ['ready', '_stampTemplate', '_attachDom', '_enableProperties', '_flushProperties', 'connectedCallback'];
            function ceOn() { return !!globalThis.__aurora_ce_trace__; }
            function ceWant(name) {
                var f = globalThis.__aurora_ce_trace_filter__;
                if (!f || !f.length) return true;
                for (var i = 0; i < f.length; i++) if (name && String(name).indexOf(f[i]) >= 0) return true;
                return false;
            }
            function ceInstId(el) {
                if (!el.__ce_trace_id__) {
                    try { Object.defineProperty(el, '__ce_trace_id__', { value: ++ceTraceCounter, configurable: true }); }
                    catch (e) { el.__ce_trace_id__ = ++ceTraceCounter; }
                }
                return el.__ce_trace_id__;
            }
            function ceCtorTag(ctor) {
                if (typeof ctor !== 'function') return 'none';
                if (!ctor.__ce_ctor_id__) {
                    try { Object.defineProperty(ctor, '__ce_ctor_id__', { value: ++ceCtorCounter, configurable: true }); }
                    catch (e) { ctor.__ce_ctor_id__ = ++ceCtorCounter; }
                }
                return (ctor.name || '?') + '@c' + ctor.__ce_ctor_id__;
            }
            // Summarize a prototype chain: at which depth each stamping-related method
            // first appears as an own property. `-` = absent anywhere in the chain.
            function ceChain(start) {
                if (!start) return 'null';
                var p = start, d = 0, found = {};
                while (p && d < 40) {
                    for (var i = 0; i < CE_STAMP_KEYS.length; i++) {
                        var k = CE_STAMP_KEYS[i];
                        if (!(k in found) && hasOwn.call(p, k)) found[k] = d;
                    }
                    p = Object.getPrototypeOf(p); d++;
                }
                var parts = [];
                for (var j = 0; j < CE_STAMP_KEYS.length; j++) {
                    var key = CE_STAMP_KEYS[j];
                    parts.push(key + (key in found ? '@' + found[key] : '=-'));
                }
                return 'depth=' + d + ' ' + parts.join(' ');
            }
            // Stamping-related OWN properties on the instance — a sign the instance was
            // patched after construction (rather than inheriting via its prototype).
            function ceOwnStamp(el) {
                var own = [];
                ['ready', '_stampTemplate', '_attachDom', '_template', 'root', '$'].forEach(function(k) {
                    try { if (hasOwn.call(el, k)) own.push(k); } catch (e) {}
                });
                return own.length ? own.join(',') : '-';
            }
            // Snapshot of rendered content so we can order it against the property system.
            function ceContent(el) {
                var kids = '?', sr = '?', tpl = '?';
                try { kids = el.childNodes ? el.childNodes.length : '?'; } catch (e) {}
                try {
                    sr = el.shadowRoot ? (el.shadowRoot.childNodes ? el.shadowRoot.childNodes.length : 0) : 'none';
                } catch (e) { sr = 'threw'; }
                try { tpl = el._template ? 'yes' : String(el._template); } catch (e) { tpl = 'threw'; }
                return 'kids=' + kids + ' shadow=' + sr + ' template=' + tpl;
            }
            function ceLog(phase, el, extra) {
                if (!ceOn()) return;
                var name; try { name = el.localName || el.nodeName || '?'; } catch (e) { name = '?'; }
                if (!ceWant(name)) return;
                console.log('[ce] ' + phase + ' ' + name + '#' + ceInstId(el) + (extra ? ' ' + extra : ''));
            }
            function ceLogName(phase, name, extra) {
                if (!ceOn() || !ceWant(name)) return;
                console.log('[ce] ' + phase + ' ' + name + (extra ? ' ' + extra : ''));
            }
            // Wrap `_enableProperties`/`_flushProperties` on an instance to log when the
            // property system runs relative to children/shadow/template appearing.
            function ceWrapPropMethods(el, name) {
                try {
                    if (el.__ce_prop_wrapped__) return;
                    Object.defineProperty(el, '__ce_prop_wrapped__', { value: true, configurable: true });
                } catch (e) { if (el.__ce_prop_wrapped__) return; el.__ce_prop_wrapped__ = true; }
                ['_enableProperties', '_flushProperties'].forEach(function(m) {
                    var orig = el[m];
                    if (typeof orig !== 'function') return;
                    el[m] = function() {
                        ceLog('before-' + m, el, ceContent(el));
                        var previousHost = activeLifecycleHost;
                        activeLifecycleHost = this;
                        try { return orig.apply(this, arguments); }
                        finally {
                            activeLifecycleHost = previousHost;
                            ceLog('after-' + m, el, ceContent(el));
                        }
                    };
                });
            }

            (function installGlobalErrorTracing() {
                if (globalThis.__aurora_global_error_tracing__) return;
                try {
                    Object.defineProperty(globalThis, '__aurora_global_error_tracing__', {
                        value: true,
                        configurable: true
                    });
                } catch (e) {
                    globalThis.__aurora_global_error_tracing__ = true;
                }
                try {
                    globalThis.addEventListener('error', function(event) {
                        try {
                            traceError('window.error',
                                event && event.error ? event.error :
                                (event && event.message ? new Error(event.message) : event));
                        } catch (e) {}
                    });
                } catch (e) {}
                try {
                    globalThis.addEventListener('unhandledrejection', function(event) {
                        try {
                            var reason = event && 'reason' in event ? event.reason : event;
                            traceError('unhandledrejection',
                                reason && reason.error ? reason.error :
                                (reason instanceof Error ? reason : new Error(String(reason))));
                        } catch (e) {}
                    });
                } catch (e) {}
            })();

            function debugProbeName(name) {
                return name === 'ytd-app' || name === 'ytd-browse' || name === 'ytd-masthead' || name === 'yt-mdx-manager';
            }

            function shouldTrack(name) {
                return !!name && name.indexOf('-') >= 0;
            }

            function getElementId(el) {
                if (!el) return '';
                try {
                    if (typeof el.id === 'string' && el.id) return el.id;
                } catch (e) {}
                try {
                    if (typeof el.getAttribute === 'function') {
                        return el.getAttribute('id') || '';
                    }
                } catch (e) {}
                return '';
            }

            function trackCustomElement(el) {
                if (!el) return;
                try {
                    if (el.__aurora_ce_tracked__) return;
                    Object.defineProperty(el, '__aurora_ce_tracked__', {
                        value: true,
                        configurable: true
                    });
                } catch (e) {
                    if (trackedCustomElements.indexOf(el) >= 0) return;
                }
                trackedCustomElements.push(el);
            }

            function parentOrShadowHost(node) {
                var next = null;
                try { next = node.parentNode || null; } catch (e) {}
                if (next) return next;
                try { next = node.host || null; } catch (e) {}
                return next || null;
            }

            // Trace helper: walk parentNode (falling back to .host across shadow
            // boundaries) and report each hop, so we can see exactly where connectivity
            // to the document breaks for an element whose connectedCallback never fires.
            function ceAncestry(el) {
                var parts = [], node = el, guard = 0;
                while (node && guard++ < 40) {
                    var tag = '?';
                    try { tag = node.nodeType === 9 ? '#document' : (node.localName || node.nodeName || ('nt' + node.nodeType)); } catch (e) {}
                    parts.push(tag);
                    if (node === document || node.nodeType === 9) break;
                    var next = parentOrShadowHost(node);
                    if (!node.parentNode) parts[parts.length - 1] += '(viaHost:' + !!next + ')';
                    node = next;
                }
                return parts.join(' < ');
            }

            function ceOwnerHints(el) {
                var parts = [], node = el, guard = 0;
                var keys = ['__dataHost', 'dataHost', '_methodHost', '__templatizeOwner', '__host'];
                while (node && guard++ < 40) {
                    for (var i = 0; i < keys.length; i++) {
                        try {
                            var owner = node[keys[i]];
                            if (owner && owner !== node) {
                                parts.push((node.localName || node.nodeName || '?') + '.' + keys[i] +
                                    '=' + (owner.localName || owner.nodeName || typeof owner));
                            }
                        } catch (e) {}
                    }
                    var next = null;
                    try { next = node.parentNode || null; } catch (e) {}
                    if (!next) {
                        try {
                            var fragmentOwner = node.__aurora_fragment_owner__;
                            if (fragmentOwner) {
                                parts.push('#fragment.__aurora_fragment_owner__=' +
                                    (fragmentOwner.localName || fragmentOwner.nodeName || typeof fragmentOwner));
                            }
                            if (node.__aurora_fragment_trace_id__) {
                                parts.push('#fragment.id=' + node.__aurora_fragment_trace_id__);
                            }
                            if (node.__aurora_fragment_creation_stack__) {
                                parts.push('#fragment.stack=' +
                                    String(node.__aurora_fragment_creation_stack__).replace(/\n/g, '>'));
                            }
                        } catch (e) {}
                        break;
                    }
                    node = next;
                }
                return parts.length ? parts.join(',') : '-';
            }

            function isActuallyConnected(el) {
                if (!el) return false;
                try {
                    if (el.isConnected === true) return true;
                } catch (e) {}
                var node = el;
                var guard = 0;
                while (node && guard++ < 1000) {
                    if (node === document) return true;
                    try {
                        if (node.nodeType === 9) return true;
                    } catch (e2) {}
                    node = parentOrShadowHost(node);
                }
                return false;
            }

            function camelCaseId(id) {
                return String(id).replace(/-([a-zA-Z0-9_])/g, function(_, ch) {
                    return String(ch).toUpperCase();
                });
            }

            function cssEscapeId(id) {
                if (globalThis.CSS && typeof CSS.escape === 'function') {
                    try { return CSS.escape(id); } catch (e) {}
                }
                return String(id).replace(/\\/g, '\\\\').replace(/"/g, '\\"');
            }

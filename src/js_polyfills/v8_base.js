
// V8 environment shims, run before the shared polyfills
// (event_constructors.js / custom_elements.js need HTMLElement,
// queueMicrotask, etc. to exist).
(function() {
    if (typeof globalThis.queueMicrotask !== 'function') {
        globalThis.queueMicrotask = function(fn) { Promise.resolve().then(fn); };
    }

    // Real EventTarget: listeners are stored per-object in `__ael`, and
    // `dispatchEvent` runs capture/target/bubble phases over the live DOM path
    // (walked via `parentNode`, extended to `document` and `window`). This is the
    // event model Polymer/ShadyDOM compose with; the previous stubs meant nothing
    // dispatched on a node ever reached its listeners.
    EventTarget.prototype.addEventListener = function(type, listener, options) {
        if (!type || typeof listener !== 'function' && (!listener || typeof listener.handleEvent !== 'function')) return;
        var capture = options === true || (options && options.capture) || false;
        if (!this.__ael) {
            try { Object.defineProperty(this, '__ael', { value: Object.create(null), writable: true, configurable: true }); }
            catch (e) { this.__ael = Object.create(null); }
        }
        var list = this.__ael[type] || (this.__ael[type] = []);
        for (var i = 0; i < list.length; i++) {
            if (list[i].listener === listener && list[i].capture === capture) return;
        }
        list.push({ listener: listener, capture: capture, once: !!(options && options.once) });
    };
    EventTarget.prototype.removeEventListener = function(type, listener, options) {
        if (!this.__ael) return;
        var list = this.__ael[type];
        if (!list) return;
        var capture = options === true || (options && options.capture) || false;
        for (var i = 0; i < list.length; i++) {
            if (list[i].listener === listener && list[i].capture === capture) { list.splice(i, 1); return; }
        }
    };
    function invokeHandlerProperty(node, event) {
        var prop = 'on' + event.type;
        var handler = null;
        try { handler = node[prop]; } catch (e) { handler = null; }
        if (typeof handler !== 'function' && node && node.nodeType === 1 && typeof node.getAttribute === 'function') {
            var attr = null;
            try { attr = node.getAttribute(prop); } catch (e) { attr = null; }
            if (typeof attr === 'string' && attr.length) {
                var cache = node.__aurora_oncache || (node.__aurora_oncache = Object.create(null));
                if (!cache[prop] || cache[prop].src !== attr) {
                    try {
                        cache[prop] = { src: attr, fn: new Function('event', attr) };
                    } catch (e) {
                        cache[prop] = { src: attr, fn: null };
                    }
                }
                handler = cache[prop].fn;
            }
        }
        if (typeof handler !== 'function') return;
        event.currentTarget = node;
        try {
            var res = handler.call(node, event);
            if (res === false && event.type !== 'error' && event.type !== 'beforeunload') {
                if (typeof event.preventDefault === 'function') event.preventDefault();
            }
        } catch (e) {
            setTimeout(function(){ throw e; }, 0);
        }
    }
    function invokeListeners(node, event, capturePhase, phase) {
        event.eventPhase = phase;
        var store = node.__ael;
        if (store) {
            var list = store[event.type];
            if (list && list.length) {
                event.currentTarget = node;
                var snapshot = list.slice();
                for (var i = 0; i < snapshot.length; i++) {
                    var entry = snapshot[i];
                    if (entry.capture !== capturePhase) continue;
                    if (entry.once) node.removeEventListener(event.type, entry.listener, entry.capture);
                    try {
                        if (typeof entry.listener === 'function') entry.listener.call(node, event);
                        else entry.listener.handleEvent(event);
                    } catch (e) { setTimeout(function(){ throw e; }, 0); }
                    if (event.__immediateStop) return;
                }
            }
        }
        if (!capturePhase && !event.__immediateStop) {
            invokeHandlerProperty(node, event);
        }
    }
    EventTarget.prototype.dispatchEvent = function(event) {
        if (!event) return true;
        // Build the propagation path: target up through ancestors, crossing a
        // shadow boundary through ShadowRoot.host for composed events, then
        // document and window (the two globals where delegated listeners live).
        var path = [];
        var n = this;
        var guard = 0;
        while (n && guard++ < 8192) {
            path.push(n);
            var parent = n.parentNode || null;
            if (!parent && event.composed && n.nodeType === 11 && n.host) parent = n.host;
            n = parent;
        }
        var isDomNode = this && typeof this === 'object' && this.nodeType !== undefined;
        if (isDomNode && typeof document !== 'undefined' && path.indexOf(document) < 0) path.push(document);
        if ((isDomNode || this === globalThis) && typeof window !== 'undefined' && path.indexOf(window) < 0) path.push(window);

        event.target = this;
        event.composedPath = function() { return path.slice(); };
        event.__immediateStop = false;
        if (event.cancelBubble === undefined) event.cancelBubble = false;
        // Capture phase: root -> target.
        for (var i = path.length - 1; i >= 1; i--) {
            invokeListeners(path[i], event, true, 1);
            if (event.cancelBubble || event.__immediateStop) break;
        }
        // Target phase.
        if (!event.cancelBubble && !event.__immediateStop) {
            invokeListeners(path[0], event, true, 2);
            if (!event.__immediateStop) invokeListeners(path[0], event, false, 2);
        }
        // Bubble phase: target+1 -> root (only if the event bubbles).
        if (event.bubbles) {
            for (var j = 1; j < path.length; j++) {
                if (event.cancelBubble || event.__immediateStop) break;
                invokeListeners(path[j], event, false, 3);
            }
        }
        event.eventPhase = 0;
        event.currentTarget = null;
        return !event.defaultPrevented;
    };


    // `style` is a prototype accessor on Element.prototype, matching Blink
    // (spec puts it on HTMLElement/SVGElement; YouTube's wrapped components
    // key their prop accessors off `Object.getOwnPropertyNames(
    // Element.prototype)`, so the placement is observable). Native element
    // wrappers carry their CSSStyleDeclaration in the hidden
    // `__aurora_style__` slot; anything else gets a JS fallback declaration.
    Object.defineProperty(Element.prototype, 'style', {
        get: function() {
            if (this.__aurora_style__) return this.__aurora_style__;
            if (!this.__aurora_proto_style__) {
                this.__aurora_proto_style__ = createFallbackStyleDeclaration();
            }
            return this.__aurora_proto_style__;
        },
        set: function(value) {
            var native = this.__aurora_style__;
            if (native) {
                native.cssText = value == null ? '' : String(value);
                return;
            }
            this.__aurora_proto_style__ = normalizeFallbackStyle(value);
        },
        configurable: true
    });

    globalThis.HTMLDocument = Document;
    globalThis.Window = function Window() {};
    globalThis.NodeList = function NodeList() {};
    globalThis.HTMLCollection = function HTMLCollection() {};
    globalThis.NamedNodeMap = function NamedNodeMap() {};
    globalThis.DOMTokenList = function DOMTokenList() {};
    globalThis.MutationRecord = function MutationRecord() {};
    globalThis.Range = function Range() {};
    globalThis.Selection = function Selection() {};
    globalThis.CSSStyleDeclaration = function CSSStyleDeclaration() {};
    globalThis.StyleSheetList = function StyleSheetList() {
        this.length = 0;
    };
    StyleSheetList.prototype.item = function(index) { return this[index] || null; };

    globalThis.CSSStyleSheet = function CSSStyleSheet() {
        this.disabled = false;
        this.href = null;
        this.media = { mediaText: '', appendMedium: function(){}, deleteMedium: function(){} };
        this.ownerNode = null;
        this.parentStyleSheet = null;
        this.title = null;
        this.type = 'text/css';
        this.cssRules = [];
    };
    CSSStyleSheet.prototype.insertRule = function(rule, index) { return index || 0; };
    CSSStyleSheet.prototype.deleteRule = function(index) {};

    // MutationObserver is implemented natively (see js_v8/mutation_observer.rs);
    // don't override it here.
    // https://w3c.github.io/IntersectionObserver/ against real layout. Not
    // done: clipping by scrolling/overflow ancestors between target and root.
    (function() {
        // Observers with targets, in creation order.
        var active = [];

        function rect(left, top, right, bottom) {
            return { x: left, y: top, left: left, top: top, right: right, bottom: bottom,
                     width: right - left, height: bottom - top };
        }
        function view() {
            var v = typeof globalThis.__aurora_view__ === 'function' ? globalThis.__aurora_view__() : null;
            return v || [globalThis.innerWidth || 0, globalThis.innerHeight || 0, 0, 0];
        }
        function parseMargin(text) {
            var parts = String(text == null || text === '' ? '0px' : text).trim().split(/\s+/).map(function(part) {
                var m = /^(-?\d*\.?\d+)(px|%)?$/.exec(part);
                if (!m || (!m[2] && parseFloat(m[1]) !== 0) || part === '') {
                    throw new SyntaxError("rootMargin must be specified in pixels or percent.");
                }
                return { value: parseFloat(m[1]), percent: m[2] === '%' };
            });
            if (parts.length > 4) throw new SyntaxError("Extra text found at the end of rootMargin.");
            parts[1] = parts[1] || parts[0];
            parts[2] = parts[2] || parts[0];
            parts[3] = parts[3] || parts[1];
            return parts;
        }
        function parseThresholds(threshold) {
            var list = threshold == null ? [0] : (Array.isArray(threshold) ? threshold.slice() : [threshold]);
            if (!list.length) list = [0];
            return list.map(Number).map(function(t) {
                if (!isFinite(t)) throw new TypeError('threshold must be a finite number');
                if (t < 0 || t > 1) throw new RangeError('threshold must be between 0 and 1');
                return t;
            }).sort(function(a, b) { return a - b; });
        }

        function IntersectionObserverEntry(init) {
            Object.defineProperty(this, '__init__', { value: init });
        }
        ['time', 'rootBounds', 'boundingClientRect', 'intersectionRect', 'isIntersecting',
         'intersectionRatio', 'target'].forEach(function(name) {
            Object.defineProperty(IntersectionObserverEntry.prototype, name, {
                get: function() { return this.__init__[name]; }, enumerable: true, configurable: true
            });
        });
        globalThis.IntersectionObserverEntry = IntersectionObserverEntry;

        function IntersectionObserver(callback, options) {
            if (typeof callback !== 'function') throw new TypeError('callback must be a function');
            options = options || {};
            var root = options.root || null;
            var state = { callback: callback, root: root, margin: parseMargin(options.rootMargin),
                          thresholds: parseThresholds(options.threshold), targets: [], queue: [], observer: this };
            Object.defineProperty(this, '__state__', { value: state });
        }
        function getter(name, get) {
            Object.defineProperty(IntersectionObserver.prototype, name, { get: get, enumerable: true, configurable: true });
        }
        getter('root', function() { return this.__state__.root; });
        getter('thresholds', function() { return this.__state__.thresholds.slice(); });
        getter('rootMargin', function() {
            return this.__state__.margin.map(function(m) { return m.value + (m.percent ? '%' : 'px'); }).join(' ');
        });
        IntersectionObserver.prototype.observe = function(target) {
            if (!target || target.nodeType !== 1) throw new TypeError('target must be an Element');
            var state = this.__state__;
            if (state.targets.some(function(t) { return t.element === target; })) return;
            state.targets.push({ element: target, index: -1, intersecting: false });
            if (active.indexOf(state) < 0) active.push(state);
            // Ask for a check after the next layout.
            if (globalThis.__aurora_observe_intersections__) globalThis.__aurora_observe_intersections__();
        };
        function deactivate(state) {
            var at = active.indexOf(state);
            if (at >= 0 && !state.targets.length) active.splice(at, 1);
        }
        IntersectionObserver.prototype.unobserve = function(target) {
            var state = this.__state__;
            state.targets = state.targets.filter(function(t) { return t.element !== target; });
            deactivate(state);
        };
        IntersectionObserver.prototype.disconnect = function() {
            this.__state__.targets = [];
            deactivate(this.__state__);
        };
        IntersectionObserver.prototype.takeRecords = function() {
            var queue = this.__state__.queue;
            this.__state__.queue = [];
            return queue;
        };
        globalThis.IntersectionObserver = IntersectionObserver;

        // Client rects are viewport-relative, so the implicit root is the
        // viewport at the origin.
        function rootRect(state, v) {
            var root = state.root && state.root.nodeType === 1
                ? state.root.getBoundingClientRect() : rect(0, 0, v[0], v[1]);
            var width = root.right - root.left, height = root.bottom - root.top;
            var px = state.margin.map(function(m, side) {
                return m.percent ? m.value * (side % 2 ? width : height) / 100 : m.value;
            });
            return rect(root.left - px[3], root.top - px[0], root.right + px[1], root.bottom + px[2]);
        }
        function contained(state, element) {
            if (!element.isConnected) return false;
            var root = state.root;
            return !root || root.nodeType !== 1 || (root !== element && root.contains(element));
        }

        function update() {
            if (!active.length) return false;
            var v = view(), notify = [];
            var time = globalThis.performance ? performance.now() : Date.now();
            active.slice().forEach(function(state) {
                var bounds = rootRect(state, v);
                state.targets.forEach(function(entry) {
                    var el = entry.element, box = rect(0, 0, 0, 0), hit = rect(0, 0, 0, 0), intersecting = false;
                    var rendered = el.__aurora_metric__ && el.__aurora_metric__('rendered');
                    if (rendered && contained(state, el)) {
                        var b = el.getBoundingClientRect();
                        box = rect(b.left, b.top, b.right, b.bottom);
                        var left = Math.max(box.left, bounds.left), top = Math.max(box.top, bounds.top);
                        var right = Math.min(box.right, bounds.right), bottom = Math.min(box.bottom, bounds.bottom);
                        // Touching edges count, so a zero-size target can intersect.
                        intersecting = left <= right && top <= bottom;
                        if (intersecting) hit = rect(left, top, right, bottom);
                    }
                    var area = box.width * box.height;
                    var ratio = area ? Math.min(1, hit.width * hit.height / area) : (intersecting ? 1 : 0);
                    var index = 0;
                    if (intersecting) {
                        while (index < state.thresholds.length && state.thresholds[index] <= ratio) index++;
                    }
                    if (index === entry.index && intersecting === entry.intersecting) return;
                    entry.index = index;
                    entry.intersecting = intersecting;
                    state.queue.push(new IntersectionObserverEntry({
                        time: time, rootBounds: bounds,
                        boundingClientRect: box,
                        intersectionRect: hit,
                        // Below the lowest threshold is not reported as intersecting.
                        isIntersecting: intersecting && index > 0,
                        intersectionRatio: ratio, target: el
                    }));
                });
                if (state.queue.length) notify.push(state);
            });
            notify.forEach(function(state) {
                var records = state.observer.takeRecords();
                if (!records.length) return;
                try { state.callback.call(state.observer, records, state.observer); }
                catch (e) { console.error('IntersectionObserver callback: ' + (e && e.stack || e)); }
            });
            return notify.length > 0;
        }
        // Called by the runtime after a layout, a scroll or observe().
        globalThis.__aurora_update_intersections__ = update;
    })();

    // https://drafts.csswg.org/resize-observer/ against Blitz layout. The
    // runtime calls the broadcast hook after layout in rounds of increasing
    // depth. Horizontal writing modes only: inline size is width.
    (function() {
        var active = [];
        var BOXES = ['content-box', 'border-box', 'device-pixel-content-box'];

        function readonly(proto, names) {
            names.forEach(function(name) {
                Object.defineProperty(proto, name, {
                    get: function() { return this.__init__[name]; }, enumerable: true, configurable: true
                });
            });
        }
        function ResizeObserverSize(inline, block) {
            Object.defineProperty(this, '__init__', { value: { inlineSize: inline, blockSize: block } });
        }
        readonly(ResizeObserverSize.prototype, ['inlineSize', 'blockSize']);
        globalThis.ResizeObserverSize = ResizeObserverSize;

        // [borderW, borderH, contentW, contentH, paddingLeft, paddingTop];
        // zeros when not rendered.
        function measure(el) {
            var s = null;
            try { s = el.__aurora_box_sizes__ && el.__aurora_box_sizes__(); } catch (e) {}
            return s || [0, 0, 0, 0, 0, 0];
        }
        function boxSize(m, box) {
            if (box === 'border-box') return [m[0], m[1]];
            var ratio = box === 'device-pixel-content-box' ? (globalThis.devicePixelRatio || 1) : 1;
            return [m[2] * ratio, m[3] * ratio];
        }
        // Depth in the flat tree: shadow roots continue to their host.
        function depth(node) {
            var d = 0;
            while (node) { node = node.parentNode || node.host || null; d++; }
            return d;
        }
        function sizes(width, height) { return Object.freeze([new ResizeObserverSize(width, height)]); }

        function ResizeObserverEntry(target, m) {
            var ratio = globalThis.devicePixelRatio || 1;
            var left = m[4], top = m[5];
            Object.defineProperty(this, '__init__', { value: {
                target: target,
                contentRect: { x: left, y: top, left: left, top: top, width: m[2], height: m[3],
                               right: left + m[2], bottom: top + m[3] },
                borderBoxSize: sizes(m[0], m[1]),
                contentBoxSize: sizes(m[2], m[3]),
                devicePixelContentBoxSize: sizes(m[2] * ratio, m[3] * ratio)
            } });
        }
        readonly(ResizeObserverEntry.prototype, ['target', 'contentRect', 'borderBoxSize',
            'contentBoxSize', 'devicePixelContentBoxSize']);
        globalThis.ResizeObserverEntry = ResizeObserverEntry;

        function ResizeObserver(callback) {
            if (!(this instanceof ResizeObserver)) throw new TypeError("Failed to construct 'ResizeObserver': Please use the 'new' operator.");
            if (typeof callback !== 'function') throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not a function.");
            Object.defineProperty(this, '__state__', { value: { callback: callback, observations: [], observer: this } });
        }
        function deactivate(state) {
            var at = active.indexOf(state);
            if (at >= 0 && !state.observations.length) active.splice(at, 1);
        }
        ResizeObserver.prototype.observe = function(target, options) {
            if (!target || target.nodeType !== 1) throw new TypeError("Failed to execute 'observe' on 'ResizeObserver': parameter 1 is not of type 'Element'.");
            var box = options && options.box !== undefined ? String(options.box) : 'content-box';
            if (BOXES.indexOf(box) < 0) throw new TypeError("Failed to execute 'observe' on 'ResizeObserver': The provided value '" + box + "' is not a valid enum value of type ResizeObserverBoxOptions.");
            var state = this.__state__;
            state.observations = state.observations.filter(function(o) { return o.target !== target; });
            // Size 0x0 counts as already reported, so only rendered, non-empty
            // targets fire on observe.
            state.observations.push({ target: target, box: box, last: [0, 0] });
            if (active.indexOf(state) < 0) active.push(state);
            if (globalThis.__aurora_observe_resizes__) globalThis.__aurora_observe_resizes__();
        };
        ResizeObserver.prototype.unobserve = function(target) {
            var state = this.__state__;
            state.observations = state.observations.filter(function(o) { return o.target !== target; });
            deactivate(state);
        };
        ResizeObserver.prototype.disconnect = function() {
            this.__state__.observations = [];
            deactivate(this.__state__);
        };
        globalThis.ResizeObserver = ResizeObserver;

        // Observations whose size changed, deeper than `limit`, per observer.
        function gather(limit) {
            var found = [];
            active.forEach(function(state) {
                var changed = [];
                state.observations.forEach(function(o) {
                    var d = depth(o.target);
                    if (d <= limit) return;
                    var m = measure(o.target), size = boxSize(m, o.box);
                    if (size[0] !== o.last[0] || size[1] !== o.last[1]) {
                        changed.push({ observation: o, measured: m, size: size, depth: d });
                    }
                });
                if (changed.length) found.push({ state: state, changed: changed });
            });
            return found;
        }
        // Delivers one round; returns the shallowest depth delivered, or -1.
        globalThis.__aurora_broadcast_resize_observations__ = function(limit) {
            var found = gather(limit), shallowest = Infinity;
            found.forEach(function(group) {
                var entries = group.changed.map(function(c) {
                    c.observation.last = c.size;
                    shallowest = Math.min(shallowest, c.depth);
                    return new ResizeObserverEntry(c.observation.target, c.measured);
                });
                var observer = group.state.observer;
                try { group.state.callback.call(observer, entries, observer); }
                catch (e) { console.error('ResizeObserver callback: ' + (e && e.stack || e)); }
            });
            return found.length ? shallowest : -1;
        };
        // Changes at or above the last delivered depth wait for the next frame,
        // and the page hears about it. Returns 1 if any were skipped.
        globalThis.__aurora_report_resize_loop__ = function(limit) {
            var skipped = gather(-1).some(function(group) {
                return group.changed.some(function(c) { return c.depth <= limit; });
            });
            if (!skipped) return 0;
            var message = 'ResizeObserver loop completed with undelivered notifications.';
            var event = typeof globalThis.ErrorEvent === 'function'
                ? new ErrorEvent('error', { message: message }) : new Event('error');
            try { globalThis.dispatchEvent(event); } catch (e) {}
            if (typeof globalThis.onerror === 'function') {
                try { globalThis.onerror(message); } catch (e) {}
            }
            return 1;
        };
    })();

    globalThis.PerformanceObserver = function PerformanceObserver(cb) { this._cb = cb; };
    PerformanceObserver.prototype.observe = function() {};
    PerformanceObserver.prototype.disconnect = function() {};
    PerformanceObserver.prototype.takeRecords = function() { return []; };
    PerformanceObserver.supportedEntryTypes = [];

    globalThis.ReportingObserver = function ReportingObserver(cb) { this._cb = cb; };
    ReportingObserver.prototype.observe = function() {};
    ReportingObserver.prototype.disconnect = function() {};
    ReportingObserver.prototype.takeRecords = function() { return []; };

    globalThis.requestIdleCallback = function(cb) {
        return setTimeout(function() {
            cb({ didTimeout: false, timeRemaining: function() { return 50; } });
        }, 1);
    };
    globalThis.cancelIdleCallback = function(id) { clearTimeout(id); };

    if (typeof WeakMap === 'function') {
        (function(NativeWeakMap) {
            var primitiveBoxes = {};
            function boxWeakKey(key) {
                if ((typeof key === 'object' && key !== null) || typeof key === 'function') {
                    return key;
                }
                var type = typeof key;
                var id = type + ':' + String(key);
                return primitiveBoxes[id] || (primitiveBoxes[id] = { value: key });
            }
            globalThis.WeakMap = function WeakMap(iterable) {
                var map = new NativeWeakMap();
                Object.defineProperty(this, '__aurora_native_weakmap__', { value: map });
                if (iterable) {
                    for (var i = 0; i < iterable.length; i++) this.set(iterable[i][0], iterable[i][1]);
                }
            };
            globalThis.WeakMap.prototype.set = function(key, value) {
                this.__aurora_native_weakmap__.set(boxWeakKey(key), value);
                return this;
            };
            globalThis.WeakMap.prototype.get = function(key) {
                return this.__aurora_native_weakmap__.get(boxWeakKey(key));
            };
            globalThis.WeakMap.prototype.has = function(key) {
                return this.__aurora_native_weakmap__.has(boxWeakKey(key));
            };
            globalThis.WeakMap.prototype.delete = function(key) {
                return this.__aurora_native_weakmap__.delete(boxWeakKey(key));
            };
        })(WeakMap);
    }

    if (!Object.prototype.some) {
        Object.defineProperty(Object.prototype, 'some', {
            value: function(callback, thisArg) {
                if (typeof callback !== 'function') return false;
                var keys = Object.keys(this);
                for (var i = 0; i < keys.length; i++) {
                    if (callback.call(thisArg, this[keys[i]], i, this)) return true;
                }
                return false;
            },
            configurable: true,
            writable: true
        });
    }

    function viewportMetric(index, fallback) {
        var v = typeof globalThis.__aurora_view__ === 'function' ? globalThis.__aurora_view__() : null;
        return v ? v[index] : fallback;
    }

    [['innerWidth', 0, 1200], ['innerHeight', 1, 800], ['outerWidth', 0, 1200], ['outerHeight', 1, 800]].forEach(function(entry) {
        Object.defineProperty(globalThis, entry[0], {
            get: function() { return viewportMetric(entry[1], entry[2]); },
            set: function(value) {
                // Replaceable: assigning shadows the accessor with the value.
                Object.defineProperty(globalThis, entry[0], {
                    value: value, writable: true, enumerable: true, configurable: true
                });
            },
            enumerable: true, configurable: true
        });
    });
    if (!('onresize' in globalThis)) globalThis.onresize = null;

    (function() {
        var tracked = [];
        function evalMedia(query) {
            var result = typeof globalThis.__aurora_match_media__ === 'function'
                ? globalThis.__aurora_match_media__(query) : null;
            return result ? [!!result[0], String(result[1])] : [false, query];
        }
        function updateTracking(mql) {
            var s = mql.__mql__;
            var changeListeners = mql.__ael && mql.__ael.change;
            var active = (changeListeners && changeListeners.length > 0)
                || s.legacy.length > 0 || typeof s.onchange === 'function';
            var idx = tracked.indexOf(mql);
            if (active && idx < 0) {
                s.lastMatches = evalMedia(s.query)[0];
                tracked.push(mql);
            } else if (!active && idx >= 0) {
                tracked.splice(idx, 1);
            }
        }
        function MediaQueryList(query) {
            var initial = evalMedia(query);
            Object.defineProperty(this, '__mql__', {
                value: { query: query, media: initial[1], lastMatches: initial[0], legacy: [], onchange: null }
            });
        }
        MediaQueryList.prototype = Object.create(globalThis.EventTarget.prototype);
        MediaQueryList.prototype.constructor = MediaQueryList;
        Object.defineProperty(MediaQueryList.prototype, 'media', {
            get: function() { return this.__mql__.media; }, enumerable: true, configurable: true
        });
        Object.defineProperty(MediaQueryList.prototype, 'matches', {
            get: function() { return evalMedia(this.__mql__.query)[0]; }, enumerable: true, configurable: true
        });
        Object.defineProperty(MediaQueryList.prototype, 'onchange', {
            get: function() { return this.__mql__.onchange; },
            set: function(fn) {
                this.__mql__.onchange = typeof fn === 'function' ? fn : null;
                updateTracking(this);
            },
            enumerable: true, configurable: true
        });
        MediaQueryList.prototype.addEventListener = function(type, listener, options) {
            globalThis.EventTarget.prototype.addEventListener.call(this, type, listener, options);
            if (type === 'change') updateTracking(this);
        };
        MediaQueryList.prototype.removeEventListener = function(type, listener, options) {
            globalThis.EventTarget.prototype.removeEventListener.call(this, type, listener, options);
            if (type === 'change') updateTracking(this);
        };
        MediaQueryList.prototype.addListener = function(fn) {
            if (typeof fn !== 'function' && (!fn || typeof fn.handleEvent !== 'function')) return;
            if (this.__mql__.legacy.indexOf(fn) < 0) this.__mql__.legacy.push(fn);
            updateTracking(this);
        };
        MediaQueryList.prototype.removeListener = function(fn) {
            var idx = this.__mql__.legacy.indexOf(fn);
            if (idx >= 0) this.__mql__.legacy.splice(idx, 1);
            updateTracking(this);
        };
        globalThis.MediaQueryList = MediaQueryList;
        globalThis.matchMedia = function(query) {
            return new MediaQueryList(String(query));
        };
        globalThis.__aurora_fire_resize_event__ = function() {
            var winEvt = new Event('resize', { bubbles: false, cancelable: false });
            winEvt.isTrusted = true;
            globalThis.dispatchEvent(winEvt);
            var vv = globalThis.visualViewport;
            if (vv) {
                var vvEvt = new Event('resize', { bubbles: false, cancelable: false });
                vvEvt.isTrusted = true;
                vv.dispatchEvent(vvEvt);
            }
            var snapshot = tracked.slice();
            for (var i = 0; i < snapshot.length; i++) {
                var mql = snapshot[i];
                var s = mql.__mql__;
                var now = evalMedia(s.query)[0];
                if (now === s.lastMatches) continue;
                s.lastMatches = now;
                var changeEvt = new MediaQueryListEvent('change', { media: s.media, matches: now });
                changeEvt.isTrusted = true;
                mql.dispatchEvent(changeEvt);
                var legacy = s.legacy.slice();
                for (var j = 0; j < legacy.length; j++) {
                    var fn = typeof legacy[j] === 'function' ? legacy[j] : legacy[j].handleEvent;
                    try { fn.call(mql, changeEvt); }
                    catch (e) { setTimeout(function() { throw e; }, 0); }
                }
            }
        };
    })();

    // VisualViewport: ytd-app.attached() does
    // `window.visualViewport.addEventListener('resize'|'scroll', ...)`; built on
    // EventTarget so resize events and live dimensions reach listeners.
    globalThis.visualViewport = (function() {
        var vv = new globalThis.EventTarget();
        [['width', 0, 1200], ['height', 1, 800], ['pageLeft', 2, 0], ['pageTop', 3, 0]].forEach(function(entry) {
            Object.defineProperty(vv, entry[0], {
                get: function() { return viewportMetric(entry[1], entry[2]); },
                enumerable: true, configurable: true
            });
        });
        vv.offsetLeft = 0; vv.offsetTop = 0;
        vv.scale = 1;
        vv.onresize = null; vv.onscroll = null;
        return vv;
    })();

    globalThis.Screen = function Screen() {
        this.colorDepth = 24; this.pixelDepth = 24;
        this.orientation = { angle: 0, type: 'landscape-primary', onchange: null };
    };
    [['width', 0, 1440], ['height', 1, 1024], ['availWidth', 0, 1440], ['availHeight', 1, 1024]].forEach(function(entry) {
        Object.defineProperty(globalThis.Screen.prototype, entry[0], {
            get: function() { return viewportMetric(entry[1], entry[2]); },
            enumerable: true, configurable: true
        });
    });
    globalThis.screen = new globalThis.Screen();

    var playerContextDefaults = {
        WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0',
            rootElementId: 'movie_player'
        },
        WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_BACKGROUND_AUDIO_PLAYER: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_BACKGROUND_AUDIO_PLAYER',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0'
        },
        WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_SFV_AUDIO_ITEM: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_SFV_AUDIO_ITEM',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0'
        },
        WEB_PLAYER_CONTEXT_CONFIG_ID_MWEB_SFV_AUDIO_ITEM: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_MWEB_SFV_AUDIO_ITEM',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0'
        }
    };
    globalThis.yt = globalThis.yt || {};
    globalThis.yt.config_ = globalThis.yt.config_ || {};
    globalThis.ytcfg = globalThis.ytcfg || {};
    globalThis.ytcfg.data_ = globalThis.ytcfg.data_ || {};
    function createPlayerContextConfig(id) {
        id = id && id !== 'undefined' && id !== 'null'
            ? String(id)
            : 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH';
        return {
            contextId: id,
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0',
            rootElementId: id === 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH'
                ? 'movie_player'
                : undefined
        };
    }
    function makePlayerContextConfigs(existing) {
        var store = Object.assign({}, playerContextDefaults, existing || {});
        if (typeof Proxy !== 'function') return store;
        return new Proxy(store, {
            get: function(target, prop) {
                if (typeof prop === 'string' && !(prop in target) &&
                    (prop.indexOf('WEB_PLAYER_CONTEXT_CONFIG_ID_') === 0 ||
                     prop === 'undefined' || prop === 'null')) {
                    target[prop] = createPlayerContextConfig(prop);
                }
                return target[prop];
            }
        });
    }
    function installPlayerContextConfigProperty(target) {
        var current = makePlayerContextConfigs(target.WEB_PLAYER_CONTEXT_CONFIGS);
        try {
            Object.defineProperty(target, 'WEB_PLAYER_CONTEXT_CONFIGS', {
                get: function() { return current; },
                set: function(value) { current = makePlayerContextConfigs(value); },
                configurable: true
            });
        } catch (e) {
            target.WEB_PLAYER_CONTEXT_CONFIGS = current;
        }
    }
    installPlayerContextConfigProperty(globalThis.yt.config_);
    installPlayerContextConfigProperty(globalThis.ytcfg.data_);
    globalThis.ytcfg.get = globalThis.ytcfg.get || function(name) { return this.data_[name]; };
    function mergeYtConfig(target, values) {
        values = values || {};
        if (values.WEB_PLAYER_CONTEXT_CONFIGS) {
            values = Object.assign({}, values, {
                WEB_PLAYER_CONTEXT_CONFIGS: Object.assign(
                    {},
                    playerContextDefaults,
                    target.WEB_PLAYER_CONTEXT_CONFIGS || {},
                    values.WEB_PLAYER_CONTEXT_CONFIGS
                )
            });
        }
        Object.assign(target, values);
        target.WEB_PLAYER_CONTEXT_CONFIGS =
            Object.assign({}, playerContextDefaults, target.WEB_PLAYER_CONTEXT_CONFIGS || {});
    }
    globalThis.ytcfg.set = globalThis.ytcfg.set || function(values) {
        mergeYtConfig(this.data_, values);
        mergeYtConfig(globalThis.yt.config_, values);
    };

    // Replace the networking-block URL stubs with a parser that handles the
    // relative URL and query-param shapes YouTube uses during bootstrap.
    function decodeUrlPart(value) {
        try { return decodeURIComponent(String(value).replace(/\+/g, ' ')); }
        catch (e) { return String(value); }
    }
    function encodeUrlPart(value) {
        return encodeURIComponent(String(value)).replace(/%20/g, '+');
    }
    function normalizeUrlPath(path) {
        var absolute = path.charAt(0) === '/';
        var trailing = path.length > 1 && path.charAt(path.length - 1) === '/';
        var parts = path.split('/');
        var out = [];
        for (var i = 0; i < parts.length; i++) {
            var part = parts[i];
            if (!part || part === '.') continue;
            if (part === '..') out.pop();
            else out.push(part);
        }
        return (absolute ? '/' : '') + out.join('/') + (trailing && out.length ? '/' : '');
    }
    function splitUrlQueryAndHash(input) {
        var rest = String(input);
        var hash = '';
        var hashIndex = rest.indexOf('#');
        if (hashIndex >= 0) {
            hash = rest.slice(hashIndex);
            rest = rest.slice(0, hashIndex);
        }
        var search = '';
        var queryIndex = rest.indexOf('?');
        if (queryIndex >= 0) {
            search = rest.slice(queryIndex);
            rest = rest.slice(0, queryIndex);
        }
        return { path: rest, search: search, hash: hash };
    }
    function parseAbsoluteUrl(input) {
        var match = /^([a-zA-Z][a-zA-Z0-9+.-]*:)(?:\/\/([^\/?#]*))?([^?#]*)(\?[^#]*)?(#.*)?$/.exec(input);
        if (!match) return null;
        var protocol = match[1].toLowerCase();
        var authority = match[2] || '';
        var pathname = match[3] || '';
        var search = match[4] || '';
        var hash = match[5] || '';
        var username = '';
        var password = '';
        var host = authority;
        var at = host.lastIndexOf('@');
        if (at >= 0) {
            var userinfo = host.slice(0, at);
            host = host.slice(at + 1);
            var colon = userinfo.indexOf(':');
            username = colon >= 0 ? userinfo.slice(0, colon) : userinfo;
            password = colon >= 0 ? userinfo.slice(colon + 1) : '';
        }
        var hostname = host;
        var port = '';
        if (hostname.charAt(0) !== '[') {
            var portIndex = hostname.lastIndexOf(':');
            if (portIndex >= 0) {
                port = hostname.slice(portIndex + 1);
                hostname = hostname.slice(0, portIndex);
            }
        }
        if (authority && !pathname) pathname = '/';
        return {
            protocol: protocol, username: username, password: password,
            host: host, hostname: hostname, port: port,
            pathname: pathname || '/', search: search, hash: hash
        };
    }
    function defaultUrlBase() {
        var loc = globalThis.location || {};
        return String(loc.href || 'https://youtube.com/');
    }
    function parseUrl(input, base) {
        var raw = String(input);
        var absolute = parseAbsoluteUrl(raw);
        if (absolute) return absolute;
        var baseParts = parseAbsoluteUrl(base ? String(base) : defaultUrlBase()) || parseAbsoluteUrl(defaultUrlBase());
        var split = splitUrlQueryAndHash(raw);
        if (raw.indexOf('//') === 0) {
            return parseAbsoluteUrl(baseParts.protocol + raw);
        }
        if (!split.path) {
            return Object.assign({}, baseParts, {
                search: split.search || baseParts.search,
                hash: split.hash
            });
        }
        var pathname = split.path.charAt(0) === '/'
            ? normalizeUrlPath(split.path)
            : normalizeUrlPath(baseParts.pathname.replace(/\/[^\/]*$/, '/') + split.path);
        return Object.assign({}, baseParts, {
            pathname: pathname || '/',
            search: split.search,
            hash: split.hash
        });
    }
    function serializeUrl(parts) {
        var auth = parts.host ? '//' + parts.host : '';
        return parts.protocol + auth + (parts.pathname || '/') + (parts.search || '') + (parts.hash || '');
    }

    globalThis.URLSearchParams = function URLSearchParams(init) {
        if (!(this instanceof URLSearchParams)) return new URLSearchParams(init);
        this._pairs = [];
        if (!init) return;
        if (typeof init === 'string') {
            var query = init.charAt(0) === '?' ? init.slice(1) : init;
            if (!query) return;
            var fields = query.split('&');
            for (var i = 0; i < fields.length; i++) {
                if (!fields[i]) continue;
                var eq = fields[i].indexOf('=');
                this.append(
                    decodeUrlPart(eq >= 0 ? fields[i].slice(0, eq) : fields[i]),
                    decodeUrlPart(eq >= 0 ? fields[i].slice(eq + 1) : '')
                );
            }
        } else if (Array.isArray(init)) {
            for (var j = 0; j < init.length; j++) this.append(init[j][0], init[j][1]);
        } else if (typeof init === 'object') {
            for (var key in init) if (Object.prototype.hasOwnProperty.call(init, key)) this.append(key, init[key]);
        }
    };
    URLSearchParams.prototype.append = function(name, value) {
        this._pairs.push([String(name), String(value)]);
    };
    URLSearchParams.prototype.delete = function(name) {
        name = String(name);
        this._pairs = this._pairs.filter(function(pair) { return pair[0] !== name; });
    };
    URLSearchParams.prototype.get = function(name) {
        name = String(name);
        for (var i = 0; i < this._pairs.length; i++) if (this._pairs[i][0] === name) return this._pairs[i][1];
        return null;
    };
    URLSearchParams.prototype.getAll = function(name) {
        name = String(name);
        return this._pairs.filter(function(pair) { return pair[0] === name; }).map(function(pair) { return pair[1]; });
    };
    URLSearchParams.prototype.has = function(name) {
        name = String(name);
        return this._pairs.some(function(pair) { return pair[0] === name; });
    };
    URLSearchParams.prototype.set = function(name, value) {
        name = String(name);
        value = String(value);
        var found = false;
        var next = [];
        for (var i = 0; i < this._pairs.length; i++) {
            if (this._pairs[i][0] === name) {
                if (!found) next.push([name, value]);
                found = true;
            } else {
                next.push(this._pairs[i]);
            }
        }
        if (!found) next.push([name, value]);
        this._pairs = next;
    };
    URLSearchParams.prototype.forEach = function(cb, thisArg) {
        for (var i = 0; i < this._pairs.length; i++) cb.call(thisArg, this._pairs[i][1], this._pairs[i][0], this);
    };
    URLSearchParams.prototype.toString = function() {
        return this._pairs.map(function(pair) { return encodeUrlPart(pair[0]) + '=' + encodeUrlPart(pair[1]); }).join('&');
    };
    URLSearchParams.prototype.entries = function() { return this._pairs.slice()[Symbol.iterator](); };
    URLSearchParams.prototype.keys = function() { return this._pairs.map(function(pair) { return pair[0]; })[Symbol.iterator](); };
    URLSearchParams.prototype.values = function() { return this._pairs.map(function(pair) { return pair[1]; })[Symbol.iterator](); };
    URLSearchParams.prototype[Symbol.iterator] = URLSearchParams.prototype.entries;

    globalThis.URL = function URL(input, base) {
        if (!(this instanceof URL)) return new URL(input, base);
        var parts = parseUrl(input, base);
        var self = this;
        function updateSearchParams() { self.searchParams = new URLSearchParams(parts.search); }
        function syncSearch() {
            var query = self.searchParams.toString();
            parts.search = query ? '?' + query : '';
        }
        Object.defineProperties(this, {
            href: { get: function() { syncSearch(); return serializeUrl(parts); }, set: function(v) { parts = parseUrl(v); updateSearchParams(); }, enumerable: true },
            origin: { get: function() { return parts.protocol + '//' + parts.host; }, enumerable: true },
            protocol: { get: function() { return parts.protocol; }, set: function(v) { parts.protocol = String(v).replace(/:*$/, ':').toLowerCase(); }, enumerable: true },
            username: { get: function() { return parts.username; }, set: function(v) { parts.username = String(v); }, enumerable: true },
            password: { get: function() { return parts.password; }, set: function(v) { parts.password = String(v); }, enumerable: true },
            host: { get: function() { return parts.host; }, set: function(v) { var p = parseAbsoluteUrl(parts.protocol + '//' + String(v) + '/'); if (p) { parts.host = p.host; parts.hostname = p.hostname; parts.port = p.port; } }, enumerable: true },
            hostname: { get: function() { return parts.hostname; }, set: function(v) { parts.hostname = String(v); parts.host = parts.hostname + (parts.port ? ':' + parts.port : ''); }, enumerable: true },
            port: { get: function() { return parts.port; }, set: function(v) { parts.port = String(v); parts.host = parts.hostname + (parts.port ? ':' + parts.port : ''); }, enumerable: true },
            pathname: { get: function() { return parts.pathname; }, set: function(v) { parts.pathname = normalizeUrlPath(String(v)); }, enumerable: true },
            search: { get: function() { syncSearch(); return parts.search; }, set: function(v) { parts.search = v ? (String(v).charAt(0) === '?' ? String(v) : '?' + String(v)) : ''; updateSearchParams(); }, enumerable: true },
            hash: { get: function() { return parts.hash; }, set: function(v) { parts.hash = v ? (String(v).charAt(0) === '#' ? String(v) : '#' + String(v)) : ''; }, enumerable: true }
        });
        updateSearchParams();
    };
    URL.prototype.toString = function() { return this.href; };
    URL.prototype.toJSON = function() { return this.href; };
    URL.createObjectURL = function() { return 'blob:aurora'; };
    URL.revokeObjectURL = function() {};

    globalThis.Blob = function Blob(parts, opts) {
        var chunks = [];
        var total = 0;
        if (parts != null) {
            var list = Array.from(parts);
            var encoder = new TextEncoder();
            for (var i = 0; i < list.length; i++) {
                var part = list[i];
                var bytes;
                if (part instanceof ArrayBuffer) {
                    bytes = new Uint8Array(part);
                } else if (ArrayBuffer.isView(part)) {
                    bytes = new Uint8Array(part.buffer, part.byteOffset, part.byteLength);
                } else if (part instanceof Blob && part._bytes instanceof Uint8Array) {
                    bytes = part._bytes;
                } else {
                    bytes = encoder.encode(String(part));
                }
                chunks.push(bytes);
                total += bytes.byteLength;
            }
        }
        var combined = new Uint8Array(total);
        var offset = 0;
        for (var j = 0; j < chunks.length; j++) {
            combined.set(chunks[j], offset);
            offset += chunks[j].byteLength;
        }
        this._bytes = combined;
        this.size = total;
        var rawType = (opts && opts.type != null) ? String(opts.type).toLowerCase() : '';
        this.type = /^[\x20-\x7e]*$/.test(rawType) ? rawType : '';
    };
    Blob.prototype.arrayBuffer = function() {
        var b = this._bytes || new Uint8Array(0);
        return Promise.resolve(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength));
    };
    Blob.prototype.bytes = function() {
        var b = this._bytes || new Uint8Array(0);
        return Promise.resolve(new Uint8Array(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength)));
    };
    Blob.prototype.text = function() {
        var b = this._bytes || new Uint8Array(0);
        return Promise.resolve(new TextDecoder().decode(b));
    };
    Blob.prototype.slice = function(start, end, contentType) {
        var b = this._bytes || new Uint8Array(0);
        var len = b.byteLength;
        var relStart = start == null ? 0 : (start < 0 ? Math.max(len + start, 0) : Math.min(start, len));
        var relEnd = end == null ? len : (end < 0 ? Math.max(len + end, 0) : Math.min(end, len));
        var sub = relEnd > relStart ? b.subarray(relStart, relEnd) : new Uint8Array(0);
        return new Blob([sub], { type: contentType || '' });
    };
    Blob.prototype.stream = function() {
        var b = this._bytes || new Uint8Array(0);
        var copy = new Uint8Array(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength));
        return new ReadableStream({
            start: function(controller) {
                if (copy.byteLength > 0) controller.enqueue(copy);
                controller.close();
            }
        });
    };
    globalThis.File = function File(parts, name, opts) {
        globalThis.Blob.call(this, parts, opts);
        this.name = name || '';
        this.lastModified = Date.now();
    };
    File.prototype = Object.create(Blob.prototype);
    File.prototype.constructor = File;

    globalThis.FormData = function FormData() {
        var m = {};
        this.append = function(k, v) { m[k] = v; };
        this.set = function(k, v) { m[k] = v; };
        this.get = function(k) { return k in m ? m[k] : null; };
        this.has = function(k) { return k in m; };
        this.delete = function(k) { delete m[k]; };
        this.forEach = function(fn) { for (var k in m) fn(m[k], k, this); };
    };

    globalThis.WebSocket = function WebSocket(url) {
        this.url = String(url);
        this.readyState = 3; // CLOSED — no socket backend
        this.bufferedAmount = 0;
        this.send = function() {};
        this.close = function() {};
        this.addEventListener = function() {};
        this.removeEventListener = function() {};
        this.onopen = null; this.onclose = null; this.onerror = null; this.onmessage = null;
    };
    WebSocket.CONNECTING = 0; WebSocket.OPEN = 1; WebSocket.CLOSING = 2; WebSocket.CLOSED = 3;

    // AbortController / AbortSignal. YouTube's kevlar_base bundle references
    // `AbortSignal` during init (fetch + scheduler plumbing); without it the
    // main module throws a ReferenceError before ytd-app boots. Built on the
    // real EventTarget above so 'abort' listeners actually fire. DOMException
    // is referenced lazily because it's a host-provided global that may not
    // exist; we fall back to a named Error when it's missing.
    if (typeof globalThis.AbortSignal !== 'function') {
        function makeAbortError(message, name) {
            message = message || 'signal is aborted without reason';
            name = name || 'AbortError';
            if (typeof globalThis.DOMException === 'function') {
                return new DOMException(message, name);
            }
            var err = new Error(message);
            err.name = name;
            return err;
        }

        function fireAbort(signal, reason) {
            if (signal.aborted) return;
            signal.aborted = true;
            signal.reason = reason === undefined ? makeAbortError() : reason;
            var event;
            try {
                event = typeof globalThis.Event === 'function'
                    ? new Event('abort')
                    : { type: 'abort' };
            } catch (e) {
                event = { type: 'abort' };
            }
            if (typeof signal.onabort === 'function') {
                try { signal.onabort.call(signal, event); } catch (e) {}
            }
            try { signal.dispatchEvent(event); } catch (e) {}
        }

        function AbortSignal() {
            EventTarget.call(this);
            this.aborted = false;
            this.reason = undefined;
            this.onabort = null;
        }
        AbortSignal.prototype = Object.create(EventTarget.prototype);
        AbortSignal.prototype.constructor = AbortSignal;
        AbortSignal.prototype.throwIfAborted = function() {
            if (this.aborted) throw this.reason;
        };

        AbortSignal.abort = function(reason) {
            var signal = new AbortSignal();
            signal.aborted = true;
            signal.reason = reason === undefined ? makeAbortError() : reason;
            return signal;
        };
        AbortSignal.timeout = function(ms) {
            var signal = new AbortSignal();
            setTimeout(function() {
                fireAbort(signal, makeAbortError('signal timed out', 'TimeoutError'));
            }, ms);
            return signal;
        };
        AbortSignal.any = function(signals) {
            var result = new AbortSignal();
            var list = Array.prototype.slice.call(signals || []);
            for (var i = 0; i < list.length; i++) {
                if (list[i] && list[i].aborted) {
                    fireAbort(result, list[i].reason);
                    return result;
                }
            }
            list.forEach(function(s) {
                if (s && typeof s.addEventListener === 'function') {
                    s.addEventListener('abort', function() { fireAbort(result, s.reason); });
                }
            });
            return result;
        };

        function AbortController() {
            this.signal = new AbortSignal();
        }
        AbortController.prototype.abort = function(reason) {
            fireAbort(this.signal, reason);
        };

        globalThis.AbortSignal = AbortSignal;
        globalThis.AbortController = AbortController;
    }
})();

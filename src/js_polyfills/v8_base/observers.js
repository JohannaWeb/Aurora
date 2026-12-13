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

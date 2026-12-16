
// V8 environment shims, run before the shared polyfills
// (event_constructors.js / custom_elements.js need HTMLElement,
// queueMicrotask, etc. to exist).
(function() {
    if (typeof globalThis.queueMicrotask !== 'function') {
        globalThis.queueMicrotask = function(fn) { Promise.resolve().then(fn); };
    }

    // Real EventTarget: listeners are stored per target in an engine-private
    // WeakMap (targets carry no own properties for them), and
    // `dispatchEvent` runs capture/target/bubble phases over the live DOM path
    // (walked via `parentNode`, extended to `document` and `window`). This is the
    // event model Polymer/ShadyDOM compose with; the previous stubs meant nothing
    // dispatched on a node ever reached its listeners.
    var listenerStores = new WeakMap();
    function listenerStore(target, create) {
        var store = listenerStores.get(target);
        if (!store && create) {
            store = Object.create(null);
            listenerStores.set(target, store);
        }
        return store;
    }
    // The listeners of `type` on `target`, for engine scripts (matchMedia).
    __aurora.__aurora_listeners__ = function(target, type) {
        var store = listenerStore(target, false);
        return (store && store[type]) || [];
    };
    EventTarget.prototype.addEventListener = function(type, listener, options) {
        if (!type || typeof listener !== 'function' && (!listener || typeof listener.handleEvent !== 'function')) return;
        var capture = options === true || (options && options.capture) || false;
        var store = listenerStore(this, true);
        var list = store[type] || (store[type] = []);
        for (var i = 0; i < list.length; i++) {
            if (list[i].listener === listener && list[i].capture === capture) return;
        }
        list.push({ listener: listener, capture: capture, once: !!(options && options.once) });
    };
    EventTarget.prototype.removeEventListener = function(type, listener, options) {
        var store = listenerStore(this, false);
        if (!store) return;
        var list = store[type];
        if (!list) return;
        var capture = options === true || (options && options.capture) || false;
        for (var i = 0; i < list.length; i++) {
            if (list[i].listener === listener && list[i].capture === capture) { list.splice(i, 1); return; }
        }
    };
    // Compiled inline handler attributes (`onclick="..."`), per element.
    var inlineHandlers = new WeakMap();
    function invokeHandlerProperty(node, event, state) {
        var prop = 'on' + event.type;
        var handler = null;
        try { handler = node[prop]; } catch (e) { handler = null; }
        if (typeof handler !== 'function' && node && node.nodeType === 1 && typeof node.getAttribute === 'function') {
            var attr = null;
            try { attr = node.getAttribute(prop); } catch (e) { attr = null; }
            if (typeof attr === 'string' && attr.length) {
                var cache = inlineHandlers.get(node);
                if (!cache) inlineHandlers.set(node, cache = Object.create(null));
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
        state.currentTarget = node;
        try {
            var res = handler.call(node, event);
            if (res === false && event.type !== 'error' && event.type !== 'beforeunload') {
                if (typeof event.preventDefault === 'function') event.preventDefault();
            }
        } catch (e) {
            setTimeout(function(){ throw e; }, 0);
        }
    }
    function invokeListeners(node, event, state, capturePhase, phase) {
        state.eventPhase = phase;
        var store = listenerStore(node, false);
        if (store) {
            var list = store[event.type];
            if (list && list.length) {
                state.currentTarget = node;
                var snapshot = list.slice();
                for (var i = 0; i < snapshot.length; i++) {
                    var entry = snapshot[i];
                    if (entry.capture !== capturePhase) continue;
                    if (entry.once) node.removeEventListener(event.type, entry.listener, entry.capture);
                    try {
                        if (typeof entry.listener === 'function') entry.listener.call(node, event);
                        else entry.listener.handleEvent(event);
                    } catch (e) { setTimeout(function(){ throw e; }, 0); }
                    if (state.immediateStop) return;
                }
            }
        }
        if (!capturePhase && !state.immediateStop) {
            invokeHandlerProperty(node, event, state);
        }
    }
    EventTarget.prototype.dispatchEvent = function dispatchEvent(event) {
        var state = __aurora.__aurora_event_state__(event);
        if (!state) {
            throw new TypeError("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'.");
        }
        if (state.dispatching) {
            throw new DOMException("Failed to execute 'dispatchEvent' on 'EventTarget': The event is already being dispatched.", 'InvalidStateError');
        }
        // Build the propagation path: target up through ancestors, crossing a
        // shadow boundary through ShadowRoot.host for composed events, then
        // document and window (the two globals where delegated listeners live).
        var path = [];
        var n = this;
        var guard = 0;
        while (n && guard++ < 8192) {
            path.push(n);
            var parent = n.parentNode || null;
            if (!parent && state.composed && n.nodeType === 11 && n.host) parent = n.host;
            n = parent;
        }
        var isDomNode = this && typeof this === 'object' && this.nodeType !== undefined;
        if (isDomNode && typeof document !== 'undefined' && path.indexOf(document) < 0) path.push(document);
        if ((isDomNode || this === globalThis) && typeof window !== 'undefined' && path.indexOf(window) < 0) path.push(window);

        state.dispatching = true;
        state.target = this;
        state.path = path;
        try {
            // Capture phase: root -> target.
            for (var i = path.length - 1; i >= 1; i--) {
                invokeListeners(path[i], event, state, true, 1);
                if (state.stop) break;
            }
            // Target phase.
            if (!state.stop) {
                invokeListeners(path[0], event, state, true, 2);
                if (!state.immediateStop) invokeListeners(path[0], event, state, false, 2);
            }
            // Bubble phase: target+1 -> root (only if the event bubbles).
            if (state.bubbles) {
                for (var j = 1; j < path.length; j++) {
                    if (state.stop) break;
                    invokeListeners(path[j], event, state, false, 3);
                }
            }
        } finally {
            state.dispatching = false;
            state.eventPhase = 0;
            state.currentTarget = null;
            state.path = [];
            state.stop = state.immediateStop = false;
        }
        return !state.defaultPrevented;
    };


    // `style` is a prototype accessor on Element.prototype, matching Blink
    // (spec puts it on HTMLElement/SVGElement; YouTube's wrapped components
    // key their prop accessors off `Object.getOwnPropertyNames(
    // Element.prototype)`, so the placement is observable). Native element
    // wrappers carry their CSSStyleDeclaration in a private slot, read
    // through `__aurora_style_of__`; anything else gets a JS fallback.
    Object.defineProperty(Element.prototype, 'style', {
        get: function() {
            var own = __aurora.__aurora_style_of__.call(this);
            if (own) return own;
            if (!this.__aurora_proto_style__) {
                this.__aurora_proto_style__ = createFallbackStyleDeclaration();
            }
            return this.__aurora_proto_style__;
        },
        set: function(value) {
            var native = __aurora.__aurora_style_of__.call(this);
            if (native) {
                native.cssText = value == null ? '' : String(value);
                return;
            }
            this.__aurora_proto_style__ = normalizeFallbackStyle(value);
        },
        configurable: true
    });

    globalThis.HTMLDocument = Document;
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

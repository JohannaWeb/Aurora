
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
    var getRootNode = Node.prototype.getRootNode;
    var ShadowRootPrototype = ShadowRoot.prototype;
    var shadowMode = Object.getOwnPropertyDescriptor(ShadowRootPrototype, 'mode').get;
    var shadowHost = Object.getOwnPropertyDescriptor(ShadowRootPrototype, 'host').get;
    function isShadowRoot(node) {
        return node != null && ShadowRootPrototype.isPrototypeOf(node);
    }
    function rootOf(node) {
        return node instanceof Node ? getRootNode.call(node) : null;
    }
    function closedRoots(root) {
        var roots = [];
        for (; isShadowRoot(root); root = rootOf(shadowHost.call(root))) {
            if (shadowMode.call(root) === 'closed') roots.push(root);
        }
        return roots;
    }
    function invokePath(path, index, event, state, capture) {
        var entry = path[index];
        state.target = entry.target;
        state.currentTarget = entry.node;
        state.closedRoots = entry.closed;
        invokeListeners(entry.node, event, state, capture, entry.atTarget ? 2 : capture ? 1 : 3);
    }
    EventTarget.prototype.dispatchEvent = function dispatchEvent(event) {
        var state = __aurora.__aurora_event_state__(event);
        if (!state) {
            throw new TypeError("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'.");
        }
        if (state.dispatching) {
            throw new DOMException("Failed to execute 'dispatchEvent' on 'EventTarget': The event is already being dispatched.", 'InvalidStateError');
        }
        var path = [];
        var node = this;
        var target = node;
        var targetRoot = rootOf(node);
        var treeRoot = targetRoot;
        var originalRoot = targetRoot;
        var closed = closedRoots(treeRoot);
        while (node && path.length < 8192) {
            path.push({ node: node, target: target, atTarget: node === target, closed: closed });
            if (node === document) {
                node = globalThis;
                closed = [];
            } else if (isShadowRoot(node)) {
                if (!state.composed && node === originalRoot) break;
                var host = shadowHost.call(node);
                treeRoot = rootOf(host);
                closed = closedRoots(treeRoot);
                if (node === targetRoot) {
                    target = host;
                    targetRoot = treeRoot;
                }
                node = host;
            } else {
                var slot = __aurora.__aurora_assigned_slot__.call(node);
                if (slot) {
                    treeRoot = rootOf(slot);
                    closed = closedRoots(treeRoot);
                }
                node = slot || node.parentNode || null;
            }
        }

        state.dispatching = true;
        state.path = path;
        try {
            for (var i = path.length - 1; i > 0 && !state.stop; i--) {
                invokePath(path, i, event, state, true);
            }
            if (!state.stop) {
                invokePath(path, 0, event, state, true);
                if (!state.immediateStop) invokePath(path, 0, event, state, false);
            }
            for (var j = 1; j < path.length && !state.stop; j++) {
                if (state.bubbles || path[j].atTarget) invokePath(path, j, event, state, false);
            }
        } finally {
            state.dispatching = false;
            state.eventPhase = 0;
            state.currentTarget = null;
            state.target = isShadowRoot(targetRoot) ? null : target;
            state.path = [];
            state.closedRoots = [];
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

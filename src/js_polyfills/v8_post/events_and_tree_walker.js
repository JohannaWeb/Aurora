// V8-only shims that depend on the shared polyfills (Event from
// event_constructors.js, the customElements registry) and on `document`
// already being installed. Runs last in the V8 bootstrap.
(function() {
    if (globalThis.DOMTokenList && typeof Symbol === 'function' && Symbol.iterator) {
        DOMTokenList.prototype[Symbol.iterator] = Array.prototype[Symbol.iterator];
    }
    // Event subtypes on top of the shared Event polyfill. Captured now, before
    // page scripts (ShadyDOM) can wrap the global; see event_constructors.js.
    var BaseEvent = globalThis.Event;
    globalThis.Event.prototype.initEvent = function(type, bubbles, cancelable) {
        this.type = type || '';
        this.bubbles = !!bubbles;
        this.cancelable = !!cancelable;
    };
    globalThis.CustomEvent.prototype.initCustomEvent = function(type, bubbles, cancelable, detail) {
        this.initEvent(type, bubbles, cancelable);
        this.detail = detail === undefined ? null : detail;
    };
    [
        'MouseEvent','KeyboardEvent','FocusEvent','InputEvent','UIEvent',
        'TouchEvent','WheelEvent','PointerEvent','CompositionEvent',
        'AnimationEvent','TransitionEvent','ProgressEvent','PopStateEvent',
        'HashChangeEvent','BeforeUnloadEvent','PageTransitionEvent',
        'StorageEvent','DragEvent','ClipboardEvent','SubmitEvent'
    ].forEach(function(name) {
        var Ctor = function(type, init) {
            BaseEvent.call(this, type, init);
            init = init || {};
            this.detail = init.detail !== undefined ? init.detail : 0;
            this.clientX = init.clientX || 0; this.clientY = init.clientY || 0;
            this.x = this.clientX; this.y = this.clientY;
            this.screenX = init.screenX !== undefined ? init.screenX : this.clientX;
            this.screenY = init.screenY !== undefined ? init.screenY : this.clientY;
            this.key = init.key || ''; this.keyCode = init.keyCode || 0;
            this.button = init.button || 0;
            this.buttons = init.buttons || 0;
            this.which = init.which !== undefined ? init.which : (this.button + 1);
            this.ctrlKey = !!init.ctrlKey; this.shiftKey = !!init.shiftKey;
            this.altKey = !!init.altKey; this.metaKey = !!init.metaKey;
            this.relatedTarget = init.relatedTarget || null;
        };
        Ctor.prototype = Object.create(globalThis.Event.prototype);
        Ctor.prototype.constructor = Ctor;
        if (name === 'MouseEvent' || name === 'PointerEvent' || name === 'KeyboardEvent') {
            Ctor.prototype.getModifierState = function(mod) {
                return (mod === 'Shift' && !!this.shiftKey)
                    || (mod === 'Control' && !!this.ctrlKey)
                    || (mod === 'Alt' && !!this.altKey)
                    || (mod === 'Meta' && !!this.metaKey);
            };
        }
        globalThis[name] = Ctor;
    });

    // Document factory and convenience shims over the native bridge.
    document.createElementNS = function(ns, tag) {
        var el = document.createElement(tag);
        var namespace = String(ns || '');
        if (/svg/i.test(namespace)) {
            try { el.namespaceURI = namespace; } catch (e) {}
            try { Object.setPrototypeOf(el, SVGElement.prototype); } catch (e) {}
        }
        return el;
    };
    // document.createComment is native (real Comment nodes, nodeType 8).
    document.createDocumentFragment = function() {
        var fragment = document.createElement('#document-fragment');
        if (typeof globalThis.__aurora_track_fragment__ === 'function') {
            try { globalThis.__aurora_track_fragment__(fragment); } catch (e) {}
        }
        return fragment;
    };
    document.importNode = function(node, deep) {
        return node && typeof node.cloneNode === 'function' ? node.cloneNode(deep) : null;
    };
    document.adoptNode = function(node) { return node; };
    document.createEvent = function(kind) {
        var Ctor = globalThis[kind] || globalThis.Event;
        return new Ctor('');
    };
    document.createRange = function() {
        return {
            selectNode: function() {}, selectNodeContents: function() {},
            setStart: function() {}, setEnd: function() {},
            collapse: function() {}, deleteContents: function() {},
            insertNode: function() {}, detach: function() {},
            cloneContents: function() { return document.createDocumentFragment(); },
            createContextualFragment: function(html) {
                var t = document.createElement('template');
                t.innerHTML = String(html);
                return t.content;
            },
            getBoundingClientRect: function() {
                return { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0 };
            }
        };
    };
    globalThis.NodeFilter = {
        FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
        SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 1, SHOW_ATTRIBUTE: 2,
        SHOW_TEXT: 4, SHOW_CDATA_SECTION: 8, SHOW_PROCESSING_INSTRUCTION: 64,
        SHOW_COMMENT: 128, SHOW_DOCUMENT: 256, SHOW_DOCUMENT_TYPE: 512,
        SHOW_DOCUMENT_FRAGMENT: 1024
    };
    document.createTreeWalker = function(root, whatToShow, filter) {
        whatToShow = whatToShow === undefined ? 0xFFFFFFFF : whatToShow;
        function accepts(n) {
            if (!n || !n.nodeType) return false;
            if (!(whatToShow & (1 << (n.nodeType - 1)))) return false;
            if (filter) {
                var f = typeof filter === 'function' ? filter : filter.acceptNode;
                if (f && f.call(filter, n) !== 1) return false;
            }
            return true;
        }
        function nextInTree(n) {
            if (n.firstChild) return n.firstChild;
            while (n && n !== root) {
                if (n.nextSibling) return n.nextSibling;
                n = n.parentNode;
            }
            return null;
        }
        return {
            root: root, currentNode: root, whatToShow: whatToShow, filter: filter || null,
            nextNode: function() {
                var n = this.currentNode;
                while (n) {
                    n = nextInTree(n);
                    if (n && accepts(n)) { this.currentNode = n; return n; }
                    if (!n) break;
                }
                return null;
            },
            firstChild: function() {
                var c = this.currentNode.firstChild;
                while (c && !accepts(c)) c = c.nextSibling;
                if (c) this.currentNode = c;
                return c || null;
            },
            lastChild: function() { return null; },
            nextSibling: function() {
                var c = this.currentNode.nextSibling;
                while (c && !accepts(c)) c = c.nextSibling;
                if (c) this.currentNode = c;
                return c || null;
            },
            previousSibling: function() { return null; },
            previousNode: function() { return null; },
            parentNode: function() {
                var p = this.currentNode.parentNode;
                if (p) this.currentNode = p;
                return p || null;
            }
        };
    };
    document.createNodeIterator = function(root, whatToShow, filter) {
        var walker = document.createTreeWalker(root, whatToShow, filter);
        return { root: root, nextNode: function() { return walker.nextNode(); }, previousNode: function() { return null; }, detach: function() {} };
    };

    function installPrototypeForward(proto, name) {
        if (!proto || !name) return;
        // Members already on generated bindings live on the prototype itself;
        // the forwarder wraps them instead of looking for an own method.
        var existing = Object.getOwnPropertyDescriptor(proto, name);
        var native = existing && typeof existing.value === 'function' ? existing.value : null;
        var forward = function() {
            if (native) return native.apply(this, arguments);
            var own = Object.prototype.hasOwnProperty.call(this, name) ? this[name] : null;
            if (typeof own === 'function' && own !== forward) {
                return own.apply(this, arguments);
            }
            return undefined;
        };
        if (native) {
            try { Object.defineProperty(forward, 'length', { value: native.length }); } catch (e) {}
        }
        try {
            Object.defineProperty(proto, name, {
                value: forward,
                configurable: true,
                writable: true
            });
        } catch (e) {
            proto[name] = forward;
        }
    }

    [
        'insertAdjacentHTML', 'insertAdjacentElement', 'insertAdjacentText'
    ].forEach(function(name) {
        installPrototypeForward(globalThis.Element && Element.prototype, name);
        installPrototypeForward(globalThis.HTMLElement && HTMLElement.prototype, name);
        installPrototypeForward(globalThis.DocumentFragment && DocumentFragment.prototype, name);
        installPrototypeForward(globalThis.Document && Document.prototype, name);
    });

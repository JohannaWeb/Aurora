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
    function elementTarget(node) {
        var target = node;
        while (target && target.nodeType !== 1) {
            target = target.parentNode || (target.nodeType === 11 ? target.host : null);
        }
        return (target && typeof target.dispatchEvent === 'function') ? target : null;
    }

    function firePointerMouseEvent(target, Ctor, type, clientX, clientY, buttons, modifiers) {
        var scrollX = window.scrollX || 0, scrollY = window.scrollY || 0;
        var event = new Ctor(type, {
            bubbles: true, cancelable: true, composed: true, view: window,
            detail: 1, clientX: clientX, clientY: clientY, button: 0, buttons: buttons,
            shiftKey: !!(modifiers & 1), ctrlKey: !!(modifiers & 2),
            altKey: !!(modifiers & 4), metaKey: !!(modifiers & 8)
        });
        event.isTrusted = true;
        event.pageX = clientX + scrollX; event.pageY = clientY + scrollY;
        event.offsetX = 0; event.offsetY = 0;
        if (Ctor === globalThis.PointerEvent) {
            event.pointerId = 1; event.pointerType = 'mouse'; event.isPrimary = true;
            event.width = 1; event.height = 1; event.pressure = buttons ? 0.5 : 0;
        }
        return target.dispatchEvent(event);
    }

    function dispatchMouseDown(target, clientX, clientY, modifiers) {
        var Pointer = globalThis.PointerEvent || globalThis.MouseEvent;
        firePointerMouseEvent(target, Pointer, 'pointerdown', clientX, clientY, 1, modifiers);
        // mousedown's default action moves focus to the clicked element (or
        // its nearest focusable ancestor), or clears it.
        if (firePointerMouseEvent(target, MouseEvent, 'mousedown', clientX, clientY, 1, modifiers)
            && typeof globalThis.__aurora_focus_from_click__ === 'function') {
            globalThis.__aurora_focus_from_click__(target);
        }
    }

    function dispatchMouseUpAndClick(releaseTarget, clickTarget, clientX, clientY, modifiers) {
        var Pointer = globalThis.PointerEvent || globalThis.MouseEvent;
        if (releaseTarget) {
            firePointerMouseEvent(releaseTarget, Pointer, 'pointerup', clientX, clientY, 0, modifiers);
            firePointerMouseEvent(releaseTarget, MouseEvent, 'mouseup', clientX, clientY, 0, modifiers);
        }
        if (!clickTarget) return true;
        var allowed = firePointerMouseEvent(clickTarget, MouseEvent, 'click', clientX, clientY, 0, modifiers);
        if (allowed && typeof globalThis.__aurora_activate__ === 'function') {
            globalThis.__aurora_activate__(clickTarget);
        }
        return allowed;
    }

    globalThis.__aurora_dispatch_mouse_down__ = function(node, clientX, clientY, modifiers) {
        var target = elementTarget(node);
        if (!target) return;
        dispatchMouseDown(target, clientX, clientY, modifiers || 0);
    };

    globalThis.__aurora_dispatch_mouse_up__ = function(releaseNode, clickNode, clientX, clientY, modifiers) {
        var releaseTarget = elementTarget(releaseNode);
        var clickTarget = elementTarget(clickNode);
        dispatchMouseUpAndClick(releaseTarget, clickTarget, clientX, clientY, modifiers || 0);
    };

    // A trusted primary-button click from the window (V8Runtime::dispatch_click):
    // pointer and mouse down/up, then click, at the element that was hit. A
    // hit on a text node targets its parent element. Returns whether click's
    // default action is still allowed.
    globalThis.__aurora_dispatch_click__ = function(node, clientX, clientY) {
        var target = elementTarget(node);
        if (!target) return true;
        dispatchMouseDown(target, clientX, clientY, 0);
        return dispatchMouseUpAndClick(target, target, clientX, clientY, 0);
    };

    // A trusted key event from the window (V8Runtime::dispatch_key), sent to
    // the focused element or the body. A press fires keydown, then keypress for
    // keys that produce text; if neither was cancelled and the target is a
    // text control, the edit is applied natively and `input` fires. Returns
    // bit 1 when the default action was prevented, bit 2 when the target is a
    // text control (which owns the key).
    globalThis.__aurora_dispatch_key__ = function(key, code, keyCode, text, modifiers, released) {
        var target = document.activeElement || document.body;
        if (!target || typeof target.dispatchEvent !== 'function') return 0;
        var edit = globalThis.__aurora_edit_text_input__;
        var editable = typeof edit === 'function' && edit(target, 'check', '');
        function fire(type, charCode) {
            var event = new KeyboardEvent(type, {
                bubbles: true, cancelable: true, composed: true, view: window,
                key: key, keyCode: type === 'keypress' ? charCode : keyCode
            });
            event.isTrusted = true;
            event.code = code;
            event.which = type === 'keypress' ? charCode : keyCode;
            event.charCode = type === 'keypress' ? charCode : 0;
            event.location = 0; event.repeat = false; event.isComposing = false;
            event.shiftKey = !!(modifiers & 1); event.ctrlKey = !!(modifiers & 2);
            event.altKey = !!(modifiers & 4); event.metaKey = !!(modifiers & 8);
            event.getModifierState = function(name) {
                return (name === 'Shift' && event.shiftKey) || (name === 'Control' && event.ctrlKey)
                    || (name === 'Alt' && event.altKey) || (name === 'Meta' && event.metaKey);
            };
            return target.dispatchEvent(event);
        }
        function fireInput(inputType, data) {
            var event = new InputEvent('input', { bubbles: true, cancelable: false, composed: true });
            event.isTrusted = true; event.inputType = inputType; event.data = data; event.isComposing = false;
            target.dispatchEvent(event);
        }
        if (released) return fire('keyup', 0) ? (editable ? 2 : 0) : (1 | (editable ? 2 : 0));
        var allowed = fire('keydown', 0);
        var chord = (modifiers & 2) || (modifiers & 8);
        if (allowed && text && !chord) {
            allowed = fire('keypress', text.charCodeAt(0));
            var printable = text !== '\r' && text !== '\n' && text !== '\t' && text !== '\b';
            if (allowed && editable && printable && edit(target, 'insertText', text)) {
                fireInput('insertText', text);
            }
            // Enter in a text field submits its form (implicit submission).
            if (allowed && editable && key === 'Enter' && typeof globalThis.__aurora_implicit_submit__ === 'function') {
                globalThis.__aurora_implicit_submit__(target);
            }
        } else if (allowed && editable && key === 'Backspace') {
            if (edit(target, 'deleteContentBackward', '')) fireInput('deleteContentBackward', null);
        }
        return (allowed ? 0 : 1) | (editable ? 2 : 0);
    };

    // An image or script finished loading (`loaded` 1) or failed (0).
    globalThis.__aurora_fire_load_event__ = function(el, loaded) {
        var type = loaded ? 'load' : 'error';
        var event = new Event(type, { bubbles: false, cancelable: false });
        event.isTrusted = true;
        el.dispatchEvent(event);
    };

    globalThis.__aurora_set_current_script__ = function(script) {
        document.currentScript = script;
    };

    // Size and position getters backed by layout (`__aurora_metric__`).
    function installMetrics(el) {
        if (el.__aurora_metric_fallbacks__) return;
        try {
            Object.defineProperty(el, '__aurora_metric_fallbacks__', {
                value: true,
                configurable: true
            });
        } catch (e) {
            el.__aurora_metric_fallbacks__ = true;
        }
        var isCustomElement = function() {
            try {
                var name = el.localName || '';
                return name.indexOf('-') >= 0;
            } catch (e) {
                return false;
            }
        };
        var connected = function() {
            try { return el.isConnected === true; } catch (e) { return false; }
        };
        var widthFallback = function() {
            if (!isCustomElement() || !connected()) return 0;
            var parent = null;
            try { parent = el.parentElement || el.parentNode || null; } catch (e) {}
            if (parent && parent !== el) {
                try {
                    var parentWidth = Number(parent.clientWidth || parent.offsetWidth || 0);
                    if (parentWidth > 0) return parentWidth;
                } catch (e2) {}
            }
            return Number(globalThis.innerWidth || 0);
        };
        var heightFallback = function() {
            if (!isCustomElement() || !connected()) return 0;
            return Number(globalThis.innerHeight || 0);
        };
        function metric(name, fallback) {
            var value = 0;
            try { value = Number(el[name] || 0); } catch (e) {}
            try {
                Object.defineProperty(el, name, {
                    configurable: true,
                    enumerable: true,
                    get: function() {
                        // Phase 8.2: prefer the real Blitz/Stylo rendered box
                        // size; fall back to any set value, then the heuristic
                        // (used only for unlaid-out / collapsed elements).
                        var native = 0;
                        try {
                            if (typeof el.__aurora_metric__ === 'function') {
                                native = Number(el.__aurora_metric__(name) || 0);
                            }
                        } catch (e) {}
                        return native || value || fallback();
                    },
                    set: function(next) {
                        value = Number(next || 0);
                    }
                });
            } catch (e) {}
        }
        var zeroFallback = function() { return 0; };
        metric('clientWidth', widthFallback);
        metric('offsetWidth', widthFallback);
        metric('scrollWidth', widthFallback);
        metric('clientHeight', heightFallback);
        metric('offsetHeight', heightFallback);
        metric('scrollHeight', heightFallback);
        // Position accessors read the Blitz/Stylo box origin (document-
        // relative) via the same native bridge; __aurora_metric__ maps
        // offsetTop→y and offsetLeft→x. scrollTop/scrollLeft stay plain
        // settable data properties (element scroll offset, 0 until scrolled).
        metric('offsetTop', zeroFallback);
        metric('offsetLeft', zeroFallback);
    }

    function performElementClick() {
        if (this.hasAttribute && this.hasAttribute('disabled')) return;
        var event = new MouseEvent('click', {
            bubbles: true, cancelable: true, composed: true, view: window, button: 0
        });
        if (typeof this.dispatchEvent === 'function'
            && this.dispatchEvent(event)
            && typeof globalThis.__aurora_activate__ === 'function') {
            globalThis.__aurora_activate__(this);
        }
    }
    if (globalThis.HTMLElement && HTMLElement.prototype) {
        HTMLElement.prototype.click = performElementClick;
    }

    if (typeof globalThis.KeyframeEffect !== 'function') {
        globalThis.KeyframeEffect = function KeyframeEffect(target, keyframes, options) {
            this.target = target || null;
            this.keyframes = keyframes || null;
            this.timing = options || {};
        };
    }
    function createAnimationStub(effect, timeline) {
        var anim = {
            playState: 'finished', currentTime: 0, startTime: 0,
            playbackRate: 1, effect: effect || null, timeline: timeline || null,
            onfinish: null, oncancel: null,
            play: function() {
                anim.playState = 'finished';
                queueMicrotask(function() {
                    if (typeof anim.onfinish === 'function') anim.onfinish({ target: anim });
                });
            },
            pause: function() {}, reverse: function() {},
            updatePlaybackRate: function() {},
            cancel: function() {
                if (typeof anim.oncancel === 'function') anim.oncancel({ target: anim });
            },
            finish: function() {
                if (typeof anim.onfinish === 'function') anim.onfinish({ target: anim });
            },
            addEventListener: function() {}, removeEventListener: function() {},
            finished: Promise.resolve()
        };
        queueMicrotask(function() {
            if (typeof anim.onfinish === 'function') anim.onfinish({ target: anim });
        });
        return anim;
    }
    if (typeof globalThis.Animation !== 'function') {
        globalThis.Animation = function Animation(effect, timeline) {
            return createAnimationStub(effect, timeline);
        };
    }
    if (document && !document.timeline) {
        document.timeline = { currentTime: 0 };
    }

    // Element decoration — called from the native bridge for every element
    // wrapper. Installs per-element JS APIs that are simpler here than native.
    globalThis.__aurora_decorate_element__ = function(el) {
        // The native classList bridge returns an array-like snapshot; DOMTokenList
        // is iterable, and YouTube spreads it in its element-name diagnostics.
        // Most wrappers inherit these through HTMLElement -> Node -> EventTarget,
        // but template/shadow stamping can surface older wrappers whose prototype
        // chain was established before the JS skeletons existed. Keep event
        // delivery available on the instance so Polymer-ready code can safely
        // attach listeners to stamped ids.
        if (typeof el.addEventListener !== 'function' && globalThis.EventTarget) {
            el.addEventListener = EventTarget.prototype.addEventListener;
            el.removeEventListener = EventTarget.prototype.removeEventListener;
            el.dispatchEvent = EventTarget.prototype.dispatchEvent;
        }
        installMetrics(el);
        el.animate = function(keyframes, options) {
            var effect = new KeyframeEffect(el, keyframes, options);
            return createAnimationStub(effect, document.timeline || null);
        };
        el.getAnimations = function() { return []; };
        el.scrollIntoView = function() {};
        el.scrollTo = function() {};
        el.scrollBy = function() {};
        if (typeof el.click !== 'function') {
            el.click = performElementClick;
        }
        el.releasePointerCapture = function() {};
        el.setPointerCapture = function() {};
        el.hasPointerCapture = function() { return false; };
    };

    // Canvas decoration — called from the native bridge for every <canvas>
    // wrapper. Stub 2D/WebGL contexts so probing code proceeds (no real pixels).
    globalThis.__aurora_install_canvas__ = function(el) {
        var noop = function() {};
        var ctx2d = {
            canvas: el, fillStyle: '#000', strokeStyle: '#000', font: '10px sans-serif',
            globalAlpha: 1, lineWidth: 1, textAlign: 'start', textBaseline: 'alphabetic',
            save: noop, restore: noop, scale: noop, rotate: noop, translate: noop,
            transform: noop, setTransform: noop, resetTransform: noop,
            clearRect: noop, fillRect: noop, strokeRect: noop,
            beginPath: noop, closePath: noop, moveTo: noop, lineTo: noop,
            bezierCurveTo: noop, quadraticCurveTo: noop, arc: noop, arcTo: noop,
            ellipse: noop, rect: noop, fill: noop, stroke: noop, clip: noop,
            isPointInPath: function() { return false; },
            drawImage: noop, createLinearGradient: function() { return { addColorStop: noop }; },
            createRadialGradient: function() { return { addColorStop: noop }; },
            createPattern: function() { return null; },
            fillText: noop, strokeText: noop,
            measureText: function(s) { return { width: String(s).length * 6 }; },
            getImageData: function(x, y, w, h) {
                return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
            },
            putImageData: noop,
            createImageData: function(w, h) {
                return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
            },
            getLineDash: function() { return []; }, setLineDash: noop
        };
        el.width = parseFloat(el.getAttribute('width')) || 300;
        el.height = parseFloat(el.getAttribute('height')) || 150;
        el.getContext = function(kind) {
            return (kind === '2d') ? ctx2d : null;
        };
        el.toDataURL = function() { return 'data:,'; };
        el.toBlob = function(cb) { if (typeof cb === 'function') queueMicrotask(function() { cb(null); }); };
        el.transferControlToOffscreen = function() { return el; };
    };

    // MediaError + HTMLMediaElement state constants (W3C HTML / MSE)
    if (typeof globalThis.MediaError !== 'function') {
        function MediaError(code, message) {
            this.code = code || 0;
            this.message = message || '';
        }
        MediaError.MEDIA_ERR_ABORTED = 1;
        MediaError.MEDIA_ERR_NETWORK = 2;
        MediaError.MEDIA_ERR_DECODE = 3;
        MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED = 4;
        MediaError.prototype.MEDIA_ERR_ABORTED = 1;
        MediaError.prototype.MEDIA_ERR_NETWORK = 2;
        MediaError.prototype.MEDIA_ERR_DECODE = 3;
        MediaError.prototype.MEDIA_ERR_SRC_NOT_SUPPORTED = 4;
        globalThis.MediaError = MediaError;
    }
    if (typeof globalThis.HTMLMediaElement === 'function') {
        var mediaConsts = {
            HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2,
            HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4,
            NETWORK_EMPTY: 0, NETWORK_IDLE: 1, NETWORK_LOADING: 2, NETWORK_NO_SOURCE: 3
        };
        Object.keys(mediaConsts).forEach(function(k) {
            globalThis.HTMLMediaElement[k] = mediaConsts[k];
            if (globalThis.HTMLMediaElement.prototype) {
                globalThis.HTMLMediaElement.prototype[k] = mediaConsts[k];
            }
        });
    }

    // Media decoration — HTMLMediaElement state wired to MediaSource
    // Extensions (via blob: URL or srcObject) and plain URL fallback.
    if (typeof globalThis.__aurora_TimeRanges__ !== 'function') {
        globalThis.__aurora_TimeRanges__ = globalThis.TimeRanges;
    }
    var scheduleMediaTask = globalThis.setTimeout;
    globalThis.__aurora_install_media_element__ = function(el) {
        if (!el || el.__media_installed__) return;
        el.__media_installed__ = true;
        var fire = function(type) {
            var ev = new Event(type);
            if (typeof el.dispatchEvent === 'function') {
                try { el.dispatchEvent(ev); } catch (e) {}
            } else {
                var handler = el['on' + type];
                if (typeof handler === 'function') {
                    try { handler.call(el, ev); } catch (e) {}
                }
            }
        };
        var state = {
            currentTime: 0, duration: NaN, paused: true, ended: false,
            seeking: false, readyState: 0, networkState: 0,
            volume: 1, muted: false, defaultMuted: false,
            playbackRate: 1, defaultPlaybackRate: 1,
            autoplay: false, loop: false, controls: false, preload: 'metadata',
            crossOrigin: null, currentSrc: el.getAttribute('src') || '',
            error: null, srcObject: null,
            videoWidth: el.localName === 'video' ? 640 : 0,
            videoHeight: el.localName === 'video' ? 360 : 0,
            textTracks: []
        };
        var attachedMediaSource = null;
        var metadataFired = false;
        var loadedDataFired = false;
        var canPlayFired = false;
        var canPlayThroughFired = false;

        function queueMediaEvent(type) {
            var source = attachedMediaSource;
            scheduleMediaTask(function() {
                if (attachedMediaSource === source) fire(type);
            }, 0);
        }

        var attachGen = 0;
        var pendingPlayResolvers = [];

        function resolvePendingPlays() {
            if (!pendingPlayResolvers.length) return;
            var list = pendingPlayResolvers.slice();
            pendingPlayResolvers.length = 0;
            for (var i = 0; i < list.length; i++) {
                try { list[i](); } catch (e) {}
            }
        }

        function detachMediaSource() {
            attachGen++;
            if (attachedMediaSource) {
                var prev = attachedMediaSource;
                attachedMediaSource = null;
                try { prev._detach(); } catch (e) {}
                state.videoWidth = 0;
                state.videoHeight = 0;
            }
            metadataFired = false;
            loadedDataFired = false;
            canPlayFired = false;
            canPlayThroughFired = false;
            state.ended = false;
            state.seeking = false;
            resolvePendingPlays();
        }

        function attachMediaSource(ms) {
            detachMediaSource();
            state.videoWidth = 0;
            state.videoHeight = 0;
            state.readyState = 0;
            state.networkState = 2;
            state.duration = NaN;
            state.error = null;
            fire('loadstart');
            var myGen = attachGen;
            scheduleMediaTask(function() {
                if (myGen !== attachGen) return;
                attachedMediaSource = ms;
                var ok = ms._attachToElement(el);
                if (!ok) {
                    attachedMediaSource = null;
                    state.error = new globalThis.MediaError(4, 'MediaSource is already attached to another media element');
                    state.networkState = 3;
                    fire('error');
                }
            }, 0);
        }

        function mediaControl(cmd, arg) {
            if (typeof globalThis.__aurora_media_control__ === 'function') {
                globalThis.__aurora_media_control__(el, cmd, arg);
            }
        }

        Object.defineProperty(el, '__aurora_media_sync__', {
            value: function(info) {
                if (!info) return;
                if (!state.seeking && typeof info.currentTime === 'number' && isFinite(info.currentTime)) {
                    state.currentTime = info.currentTime;
                }
                if (info.dimensionsChanged && info.videoWidth > 0 && info.videoHeight > 0) {
                    state.videoWidth = info.videoWidth;
                    state.videoHeight = info.videoHeight;
                    fire('resize');
                }
                if (info.timeupdate) {
                    fire('timeupdate');
                }
                if (info.waiting && !state.ended && !state.paused) {
                    if (state.readyState > 2) state.readyState = 2;
                    canPlayFired = false;
                    fire('waiting');
                }
                if (info.resumed && !state.ended && !state.paused) {
                    if (state.readyState < 3) state.readyState = 3;
                    canPlayFired = true;
                    fire('canplay');
                    fire('playing');
                }
                if (info.ended && !state.ended) {
                    state.ended = true;
                    state.paused = true;
                    fire('ended');
                }
            },
            configurable: true
        });

        var seekGen = 0;
        var audioTracks = typeof globalThis.AudioTrackList === 'function' ? new globalThis.AudioTrackList() : [];
        var videoTracks = typeof globalThis.VideoTrackList === 'function' ? new globalThis.VideoTrackList() : [];
        Object.defineProperty(el, 'audioTracks', {
            get: function() { return audioTracks; },
            enumerable: true,
            configurable: true
        });
        Object.defineProperty(el, 'videoTracks', {
            get: function() { return videoTracks; },
            enumerable: true,
            configurable: true
        });

        function isTimeBuffered(t) {
            if (!attachedMediaSource) return true;
            var buf = attachedMediaSource._computeBuffered();
            var isEnded = attachedMediaSource.readyState === 'ended';
            if (t <= 0.001 && buf.length > 0 && buf.start(0) < 0.25 && buf.end(0) > buf.start(0)) {
                return true;
            }
            for (var i = 0; i < buf.length; i++) {
                var start = buf.start(i);
                var end = buf.end(i);
                if (isEnded) {
                    if (t >= start - 0.05 && t <= end + 0.05) return true;
                } else {
                    if (t >= start - 0.05 && t < end - 1e-4) return true;
                }
            }
            if (isEnded && buf.length > 0) {
                var lastEnd = buf.end(buf.length - 1);
                if (t >= lastEnd - 0.05) return true;
            }
            return false;
        }

        function completeSeekIfReady(gen, fromEndOfStream) {
            if (!state.seeking || gen !== seekGen) return;
            if (!fromEndOfStream && !isTimeBuffered(state.currentTime)) return;
            var myGen = gen;
            queueMediaTask(function() {
                if (!state.seeking || myGen !== seekGen) return;
                if (isFinite(state.duration) && state.currentTime > state.duration) {
                    state.currentTime = state.duration;
                }
                mediaControl('seek', state.currentTime);
                state.seeking = false;
                var targetReady = (attachedMediaSource && attachedMediaSource.readyState === 'ended') ? 4 : 3;
                if (state.readyState < targetReady) state.readyState = targetReady;
                fire('timeupdate');
                fire('seeked');
                if (attachedMediaSource && attachedMediaSource.readyState === 'ended'
                    && isFinite(state.duration) && state.currentTime >= state.duration - 1e-4
                    && !state.ended) {
                    state.ended = true;
                    state.paused = true;
                    fire('ended');
                } else if (!state.paused) {
                    resolvePendingPlays();
                }
            });
        }

        function performSeek(target) {
            var t = Number(target);
            if (isNaN(t)) return;
            if (t < 0) t = 0;
            if (isFinite(state.duration) && state.duration >= 0 && t > state.duration) {
                t = state.duration;
            }
            if (!isFinite(t)) return;
            state.currentTime = t;
            state.ended = false;
            state.seeking = true;
            seekGen++;
            var gen = seekGen;
            mediaControl('seek', t);
            var bufferedNow = isTimeBuffered(t);
            if (attachedMediaSource && !bufferedNow && state.readyState > 1) {
                state.readyState = 1;
                canPlayFired = false;
            }
            queueMediaEvent('seeking');
            if (attachedMediaSource && !bufferedNow && !state.paused) {
                queueMediaEvent('waiting');
            }
            if (bufferedNow) {
                completeSeekIfReady(gen, false);
            }
        }

        function queueMediaTask(fn) {
            scheduleMediaTask(fn, 0);
        }

        Object.defineProperty(el, '__aurora_mse_update__', {
            value: function(info) {
                if (!attachedMediaSource || !info) return;
                if (typeof info.duration === 'number' && !isNaN(info.duration) && info.duration !== state.duration) {
                    state.duration = info.duration;
                    queueMediaEvent('durationchange');
                }
                if (info.hasInit && !metadataFired) {
                    metadataFired = true;
                    if (state.readyState < 1) state.readyState = 1;
                    queueMediaEvent('loadedmetadata');
                }
                var bufferedAtPos = isTimeBuffered(state.currentTime);
                if (metadataFired && !info.ended && !state.seeking && !bufferedAtPos && state.readyState > 1) {
                    state.readyState = 1;
                    canPlayFired = false;
                    if (!state.paused) {
                        queueMediaEvent('waiting');
                    }
                }
                var seekReady = state.seeking && (bufferedAtPos || info.ended);
                if (seekReady) {
                    completeSeekIfReady(seekGen, !!info.ended);
                }
                if (info.hasBuffered && (bufferedAtPos || info.ended)) {
                    if (!state.seeking || seekReady) {
                        var targetReady = info.ended ? 4 : 3;
                        if (state.readyState < targetReady) state.readyState = targetReady;
                        if (!loadedDataFired) {
                            loadedDataFired = true;
                            queueMediaEvent('loadeddata');
                        }
                        if (!canPlayFired) {
                            canPlayFired = true;
                            queueMediaEvent('canplay');
                            if (!state.paused) {
                                queueMediaEvent('playing');
                                queueMediaTask(resolvePendingPlays);
                            } else if (state.autoplay) {
                                el.play();
                            }
                        }
                        if (info.ended && !canPlayThroughFired) {
                            canPlayThroughFired = true;
                            queueMediaEvent('canplaythrough');
                        }
                    }
                }
                if (info.ended) {
                    state.networkState = 1;
                }
            },
            configurable: true
        });

        Object.defineProperty(el, '__aurora_mse_error__', {
            value: function(kind) {
                if (state.readyState === 0) {
                    state.error = new globalThis.MediaError(4, 'MSE ' + kind + ' error before HAVE_METADATA');
                    state.networkState = 3;
                    scheduleMediaTask(function() { fire('error'); }, 0);
                    if (attachedMediaSource) {
                        var ms = attachedMediaSource;
                        attachedMediaSource = null;
                        ms._detach();
                    }
                } else {
                    var code = (kind === 'network') ? 2 : 3;
                    state.error = new globalThis.MediaError(code, 'MSE ' + kind + ' error');
                    state.networkState = 1;
                    queueMediaEvent('error');
                }
            },
            configurable: true
        });

        [
            'duration','paused','ended','seeking','readyState',
            'networkState','defaultMuted',
            'defaultPlaybackRate','autoplay','loop','controls','preload',
            'crossOrigin','currentSrc','error','videoWidth',
            'videoHeight','textTracks'
        ].forEach(function(key) {
            Object.defineProperty(el, key, {
                get: function() { return state[key]; },
                set: function(v) { state[key] = v; },
                configurable: true,
                enumerable: true
            });
        });
        Object.defineProperty(el, 'currentTime', {
            get: function() { return state.currentTime; },
            set: function(v) {
                performSeek(v);
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'playbackRate', {
            get: function() { return state.playbackRate; },
            set: function(v) {
                var r = Number(v);
                if (!isFinite(r) || r <= 0) return;
                state.playbackRate = r;
                mediaControl('rate', r);
                fire('ratechange');
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'volume', {
            get: function() { return state.volume; },
            set: function(v) {
                var n = Number(v);
                if (!isFinite(n) || n < 0 || n > 1) return;
                state.volume = n;
                mediaControl('volume', n);
                fire('volumechange');
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'muted', {
            get: function() { return state.muted; },
            set: function(v) {
                var b = Boolean(v);
                if (b === state.muted) return;
                state.muted = b;
                mediaControl('muted', b);
                fire('volumechange');
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'srcObject', {
            get: function() { return state.srcObject; },
            set: function(v) {
                state.srcObject = v || null;
                if (v && typeof MediaSource === 'function' && v instanceof MediaSource) {
                    state.currentSrc = '';
                    attachMediaSource(v);
                } else {
                    detachMediaSource();
                    state.readyState = 0;
                    state.networkState = 0;
                }
            },
            configurable: true,
            enumerable: true
        });
        el.HAVE_NOTHING = 0; el.HAVE_METADATA = 1; el.HAVE_CURRENT_DATA = 2;
        el.HAVE_FUTURE_DATA = 3; el.HAVE_ENOUGH_DATA = 4;
        el.NETWORK_EMPTY = 0; el.NETWORK_IDLE = 1; el.NETWORK_LOADING = 2; el.NETWORK_NO_SOURCE = 3;
        Object.defineProperty(el, 'buffered', {
            get: function() {
                if (attachedMediaSource) return attachedMediaSource._computeBuffered();
                return new TimeRanges([]);
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'played', {
            get: function() { return new TimeRanges(state.currentTime > 0 ? [[0, state.currentTime]] : []); },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'seekable', {
            get: function() {
                if (attachedMediaSource) {
                    var duration = attachedMediaSource.duration;
                    if (isNaN(duration)) return new TimeRanges([]);
                    if (isFinite(duration)) return new TimeRanges([[0, duration]]);
                    var buffered = attachedMediaSource._computeBuffered();
                    var live = attachedMediaSource._liveSeekableRange;
                    if (!buffered.length) return new TimeRanges(live ? [live] : []);
                    var end = buffered.end(buffered.length - 1);
                    return new TimeRanges([live
                        ? [Math.min(live[0], buffered.start(0)), Math.max(live[1], end)]
                        : [0, end]]);
                }
                return new TimeRanges(isFinite(state.duration) && state.duration > 0 ? [[0, state.duration]] : []);
            },
            configurable: true,
            enumerable: true
        });

        var origSetAttr = el.setAttribute;
        var origRemoveAttr = el.removeAttribute;
        function applySrc(raw) {
            var nextSrc = String(raw || '');
            detachMediaSource();
            state.srcObject = null;
            state.currentSrc = nextSrc;
            if (!nextSrc) {
                state.readyState = 0;
                state.networkState = 0;
                state.duration = NaN;
                return;
            }
            var resolved = typeof globalThis.__aurora_resolve_object_url__ === 'function'
                ? globalThis.__aurora_resolve_object_url__(nextSrc)
                : null;
            if (resolved && typeof MediaSource === 'function' && resolved instanceof MediaSource) {
                attachMediaSource(resolved);
                return;
            }
            if (/^blob:/i.test(state.currentSrc) && !resolved) {
                state.readyState = 0;
                state.networkState = 2;
                state.error = null;
                fire('loadstart');
                var errSrc = state.currentSrc;
                scheduleMediaTask(function() {
                    if (state.currentSrc !== errSrc || attachedMediaSource) return;
                    state.error = new globalThis.MediaError(4, 'Failed to resolve blob URL');
                    state.networkState = 3;
                    fire('error');
                }, 0);
                return;
            }
            state.networkState = 2;
            fire('loadstart');
            queueMicrotask(function() {
                if (state.currentSrc !== nextSrc || attachedMediaSource) return;
                state.readyState = 4;
                state.networkState = 1;
                if (isNaN(state.duration)) state.duration = 0;
                fire('loadedmetadata'); fire('loadeddata'); fire('canplay'); fire('canplaythrough');
                if (state.autoplay) el.play();
            });
        }
        if (typeof origSetAttr === 'function') {
            el.setAttribute = function(name, value) {
                origSetAttr.call(this, name, value);
                if (String(name).toLowerCase() === 'src') applySrc(value);
            };
        }
        if (typeof origRemoveAttr === 'function') {
            el.removeAttribute = function(name) {
                origRemoveAttr.call(this, name);
                if (String(name).toLowerCase() === 'src') {
                    state.currentSrc = '';
                }
            };
        }
        Object.defineProperty(el, 'src', {
            get: function() { return state.currentSrc; },
            set: function(v) {
                var s = String(v || '');
                if (typeof origSetAttr === 'function') {
                    try { origSetAttr.call(el, 'src', s); } catch (e) {}
                }
                applySrc(s);
            },
            configurable: true,
            enumerable: true
        });
        el.load = function() {
            detachMediaSource();
            state.readyState = 0;
            state.duration = NaN;
            state.currentTime = 0;
            var resolved = state.currentSrc && typeof globalThis.__aurora_resolve_object_url__ === 'function'
                ? globalThis.__aurora_resolve_object_url__(state.currentSrc)
                : null;
            if (resolved && typeof MediaSource === 'function' && resolved instanceof MediaSource) {
                attachMediaSource(resolved);
                return;
            }
            if (/^blob:/i.test(state.currentSrc) && !resolved) {
                state.readyState = 0;
                state.networkState = 2;
                state.error = null;
                fire('loadstart');
                var errSrc = state.currentSrc;
                scheduleMediaTask(function() {
                    if (state.currentSrc !== errSrc || attachedMediaSource) return;
                    state.error = new globalThis.MediaError(4, 'Failed to resolve blob URL');
                    state.networkState = 3;
                    fire('error');
                }, 0);
                return;
            }
            state.networkState = state.currentSrc ? 2 : 0;
            fire('emptied');
            if (state.currentSrc) fire('loadstart');
        };
        el.canPlayType = function(type) {
            if (typeof type !== 'string') return '';
            var t = type.trim();
            if (!t) return '';
            if (typeof globalThis.__aurora_mse_is_type_supported__ === 'function') {
                if (globalThis.__aurora_mse_is_type_supported__(t)) return 'probably';
            }
            if (/;\s*codecs\s*=/i.test(t)) return '';
            return /^(video|audio)\/(mp4|webm|ogg)\b/i.test(t) ? 'maybe' : '';
        };
        el.getVideoPlaybackQuality = function() {
            var q = typeof globalThis.__aurora_media_quality__ === 'function'
                ? globalThis.__aurora_media_quality__(el)
                : null;
            return {
                creationTime: typeof performance !== 'undefined' && performance.now ? performance.now() : 0,
                totalVideoFrames: q ? q.totalVideoFrames : 0,
                droppedVideoFrames: q ? q.droppedVideoFrames : 0,
                corruptedVideoFrames: q ? q.corruptedVideoFrames : 0
            };
        };
        el.play = function() {
            if (state.ended) {
                performSeek(0);
            }
            state.paused = false;
            state.ended = false;
            mediaControl('play', 0);
            if (!attachedMediaSource) state.readyState = Math.max(state.readyState, 4);
            queueMediaEvent('play');
            if (attachedMediaSource && (state.readyState < 3 || (state.seeking && !isTimeBuffered(state.currentTime)))) {
                if (state.readyState >= 1) {
                    queueMediaEvent('waiting');
                }
                return new Promise(function(resolve) {
                    pendingPlayResolvers.push(resolve);
                });
            }
            if (state.readyState >= 3) queueMediaEvent('playing');
            return Promise.resolve();
        };
        el.pause = function() {
            if (state.paused) return;
            state.paused = true;
            mediaControl('pause', 0);
            fire('pause');
        };
        el.fastSeek = function(t) { el.currentTime = Number(t) || 0; };
        el.addTextTrack = function(kind, label, lang) {
            var track = {
                kind: kind || 'subtitles', label: label || '', language: lang || '',
                mode: 'disabled', cues: [], activeCues: [],
                addEventListener: function(){}, removeEventListener: function(){},
                addCue: function(){}, removeCue: function(){}
            };
            state.textTracks.push(track);
            return track;
        };
        el.captureStream = function() {
            return { getTracks: function(){ return []; }, getAudioTracks: function(){ return []; },
                getVideoTracks: function(){ return []; }, addTrack: function(){}, removeTrack: function(){} };
        };
        if (state.currentSrc) applySrc(state.currentSrc);
    };

    document.getElementsByName = function(name) {
        return document.querySelectorAll('[name="' + String(name) + '"]');
    };
    // Route window/document events through the real JS EventTarget so listeners
    // added via addEventListener actually receive dispatched events (and
    // delegated/bubbling events from elements reach document/window).
    document.addEventListener = EventTarget.prototype.addEventListener;
    document.removeEventListener = EventTarget.prototype.removeEventListener;
    document.dispatchEvent = EventTarget.prototype.dispatchEvent;
    document.readyState = 'loading';
    document.hidden = false;
    document.visibilityState = 'visible';
    document.currentScript = null;
    document.compatMode = 'CSS1Compat';
    document.characterSet = 'UTF-8';
    document.referrer = '';
    document.contentType = 'text/html';
    document.implementation = {
        hasFeature: function() { return true; },
        createHTMLDocument: function() { return document; },
        createDocumentType: function() { return null; }
    };
    document.write = function() {};
    document.writeln = function() {};
    document.open = function() {};
    document.close = function() {};
    document.execCommand = function() { return false; };
    document.hasFocus = function() { return false; };
    document.getSelection = function() { return null; };
    // `document.elementFromPoint` is provided natively (hit-tests Blitz layout).
    // Only install a null stub if the native binding is missing.
    if (typeof document.elementFromPoint !== 'function') {
        document.elementFromPoint = function() { return null; };
    }
    // The document's own elements get their wrappers before
    // __aurora_decorate_element__ exists, so they need these separately.
    [document.documentElement, document.head, document.body].forEach(function(el) {
        if (el) installMetrics(el);
    });
    document.scrollingElement = document.documentElement || null;

    // StyleSheetList and CSSStyleSheet wiring.
    (function() {
        var list = new globalThis.StyleSheetList();
        var sheetsMap = new WeakMap();

        function getOrCreateSheet(node) {
            var sheet = sheetsMap.get(node);
            if (!sheet) {
                sheet = new globalThis.CSSStyleSheet();
                sheet.ownerNode = node;
                if (node.localName === 'link') sheet.href = node.getAttribute('href');
                sheetsMap.set(node, sheet);
            }
            return sheet;
        }

        function sync() {
            if (!document.querySelectorAll) return;
            var nodes = document.querySelectorAll('style, link[rel="stylesheet"]');
            // Reset the list length and contents.
            for (var j = 0; j < list.length; j++) delete list[j];
            list.length = 0;

            for (var i = 0; i < nodes.length; i++) {
                var node = nodes[i];
                var sheet = getOrCreateSheet(node);
                list[i] = sheet;
                list.length++;
            }
        }

        Object.defineProperty(document, 'styleSheets', {
            get: function() { sync(); return list; },
            configurable: true
        });

        // Add .sheet property to <style> and <link> elements.
        try {
            Object.defineProperty(globalThis.HTMLStyleElement.prototype, 'sheet', {
                get: function() { return getOrCreateSheet(this); },
                configurable: true
            });
            Object.defineProperty(globalThis.HTMLLinkElement.prototype, 'sheet', {
                get: function() {
                    if (this.rel !== 'stylesheet') return null;
                    return getOrCreateSheet(this);
                },
                configurable: true
            });
        } catch (e) {}
    })();

    document.fonts = {
        ready: Promise.resolve(),
        load: function() { return Promise.resolve([]); },
        check: function() { return true; },
        addEventListener: function() {}, removeEventListener: function() {}
    };

    globalThis.addEventListener = EventTarget.prototype.addEventListener;
    globalThis.removeEventListener = EventTarget.prototype.removeEventListener;
    globalThis.dispatchEvent = EventTarget.prototype.dispatchEvent;

    // ShadyDOM saves "native" copies as __shady_native_* before patching; our
    // flat global has no EventTarget/Window prototype chain for it to harvest
    // from, so it skips the save and later calls land on undefined. Predefine.
    globalThis.__shady_native_addEventListener = globalThis.addEventListener;
    globalThis.__shady_native_removeEventListener = globalThis.removeEventListener;
    globalThis.__shady_native_dispatchEvent = globalThis.dispatchEvent;
    document.__shady_native_addEventListener = document.addEventListener;
    document.__shady_native_removeEventListener = document.removeEventListener;
    document.__shady_native_dispatchEvent = document.dispatchEvent;
    document.__shady_native_createElement = document.createElement;
    document.__shady_native_createTextNode = document.createTextNode;
    document.__shady_native_importNode = document.importNode;
    // The viewport's scroll position, shared with the window (CSSOM View).
    (function() {
        function position(index) {
            var v = typeof globalThis.__aurora_view__ === 'function' ? globalThis.__aurora_view__() : null;
            return v ? v[index] : 0;
        }
        [['scrollX', 2], ['pageXOffset', 2], ['scrollY', 3], ['pageYOffset', 3]].forEach(function(entry) {
            Object.defineProperty(globalThis, entry[0], {
                get: function() { return position(entry[1]); },
                set: function(value) {
                    // Replaceable: assigning shadows the accessor with the value.
                    Object.defineProperty(globalThis, entry[0], {
                        value: value, writable: true, enumerable: true, configurable: true
                    });
                },
                enumerable: true, configurable: true
            });
        });
        // scrollTo(x, y) or scrollTo({left, top, behavior}); scrollBy is relative.
        function target(args, relative) {
            var x = relative ? 0 : position(2), y = relative ? 0 : position(3);
            if (args.length >= 2) {
                x = Number(args[0]) || 0;
                y = Number(args[1]) || 0;
            } else if (args.length === 1 && args[0] !== null && typeof args[0] === 'object') {
                if (args[0].left !== undefined) x = Number(args[0].left) || 0;
                if (args[0].top !== undefined) y = Number(args[0].top) || 0;
            }
            return relative ? [position(2) + x, position(3) + y] : [x, y];
        }
        function scrollTo() {
            var to = target(arguments, false);
            globalThis.__aurora_scroll_to__(to[0], to[1]);
        }
        globalThis.scrollTo = scrollTo;
        globalThis.scroll = scrollTo;
        globalThis.scrollBy = function scrollBy() {
            var to = target(arguments, true);
            globalThis.__aurora_scroll_to__(to[0], to[1]);
        };
        globalThis.__aurora_fire_scroll_event__ = function() {
            var event = new Event('scroll', { bubbles: true, cancelable: false });
            event.isTrusted = true;
            document.dispatchEvent(event);
            // EventTarget here does not know about event handler properties.
            if (typeof globalThis.onscroll === 'function') globalThis.onscroll(event);
        };
    })();
    globalThis.frames = globalThis;
    globalThis.parent = globalThis;
    globalThis.top = globalThis;
    globalThis.open = function(url) {
        if (url === undefined || url === null) return null;
        var raw = String(url).trim();
        if (!raw || raw === 'about:blank') return null;
        var base = (globalThis.location && globalThis.location.href) ? globalThis.location.href : undefined;
        try {
            var next = base ? new URL(raw, base) : new URL(raw);
            if (typeof globalThis.__aurora_navigate__ === 'function') {
                globalThis.__aurora_navigate__(next.href);
            }
        } catch (e) {}
        return null;
    };
    globalThis.close = function() {};
    globalThis.focus = function() {};
    globalThis.blur = function() {};
    globalThis.confirm = function() { return false; };
    globalThis.prompt = function() { return null; };
    globalThis.postMessage = function(message, targetOrigin, transfer) {
        var opts = (targetOrigin && typeof targetOrigin === 'object') ? targetOrigin : null;
        var originArg = opts ? (opts.targetOrigin != null ? String(opts.targetOrigin) : '/') : (targetOrigin != null ? String(targetOrigin) : '*');
        var ports = (opts && Array.isArray(opts.transfer)) ? opts.transfer.slice()
            : (Array.isArray(transfer) ? transfer.slice() : []);
        var curOrigin = (globalThis.location && globalThis.location.origin) ? String(globalThis.location.origin) : 'null';
        if (originArg !== '*' && originArg !== '/' && originArg !== curOrigin) {
            return;
        }
        setTimeout(function() {
            var ev = typeof MessageEvent === 'function'
                ? new MessageEvent('message', { data: message, origin: curOrigin, source: globalThis, ports: ports })
                : { type: 'message', data: message, origin: curOrigin, source: globalThis, ports: ports };
            if (typeof globalThis.dispatchEvent === 'function') {
                globalThis.dispatchEvent(ev);
            } else if (typeof globalThis.onmessage === 'function') {
                globalThis.onmessage(ev);
            }
        }, 0);
    };
    globalThis.getSelection = function() { return null; };
    globalThis.reportError = function() {};

    // Navigator extras (the native bridge only sets userAgent).
    navigator.language = 'en-US';
    navigator.languages = ['en-US', 'en'];
    navigator.platform = 'Linux x86_64';
    navigator.vendor = 'Google Inc.';
    navigator.userAgentData = {
        brands: [
            { brand: 'Chromium', version: '137' },
            { brand: 'Google Chrome', version: '137' },
            { brand: 'Not/A)Brand', version: '24' }
        ],
        mobile: false,
        platform: 'Linux',
        getHighEntropyValues: function() {
            return Promise.resolve({
                architecture: 'x86', bitness: '64', model: '',
                platformVersion: '6.0.0', uaFullVersion: '137.0.0.0', fullVersionList: []
            });
        }
    };
    navigator.appName = 'Netscape';
    navigator.appVersion = (typeof navigator.userAgent === 'string' && navigator.userAgent.indexOf('Mozilla/') === 0)
        ? navigator.userAgent.slice('Mozilla/'.length)
        : '5.0';
    navigator.product = 'Gecko';
    navigator.cookieEnabled = true;
    navigator.onLine = true;
    navigator.doNotTrack = null;
    navigator.hardwareConcurrency = 8;
    navigator.maxTouchPoints = 0;
    navigator.webdriver = false;
    navigator.deviceMemory = 8;
    navigator.sendBeacon = function(url, data) {
        if (!url) return false;
        try {
            if (typeof fetch === 'function') {
                fetch(String(url), { method: 'POST', body: data == null ? '' : data }).catch(function() {});
            }
            return true;
        } catch (e) {
            return false;
        }
    };
    navigator.plugins = []; navigator.mimeTypes = [];
    navigator.connection = { effectiveType: '4g', downlink: 10, rtt: 50, saveData: false, addEventListener: function() {}, removeEventListener: function() {} };
    navigator.mediaCapabilities = {
        decodingInfo: function(config) {
            var unsupported = { supported: false, smooth: false, powerEfficient: false, keySystemAccess: null };
            if (!config || typeof config !== 'object') {
                return Promise.reject(new TypeError('Failed to execute \'decodingInfo\' on \'MediaCapabilities\': parameter 1 is not an object.'));
            }
            if (config.type !== 'file' && config.type !== 'media-source') {
                return Promise.reject(new TypeError('Failed to execute \'decodingInfo\' on \'MediaCapabilities\': invalid decoding type.'));
            }
            if (!config.video && !config.audio) {
                return Promise.reject(new TypeError('Failed to execute \'decodingInfo\' on \'MediaCapabilities\': must specify video or audio configuration.'));
            }
            if (config.keySystemConfiguration) {
                return Promise.resolve(unsupported);
            }
            var checkMime = typeof globalThis.__aurora_mse_is_type_supported__ === 'function'
                ? globalThis.__aurora_mse_is_type_supported__
                : function() { return false; };
            if (config.video) {
                var v = config.video;
                if (typeof v.contentType !== 'string' || !checkMime(v.contentType)) {
                    return Promise.resolve(unsupported);
                }
                if (!(Number(v.width) > 0) || !(Number(v.height) > 0) || !(Number(v.bitrate) > 0) || !(Number(v.framerate) > 0)) {
                    return Promise.resolve(unsupported);
                }
            }
            if (config.audio) {
                var a = config.audio;
                if (typeof a.contentType !== 'string' || !checkMime(a.contentType)) {
                    return Promise.resolve(unsupported);
                }
            }
            return Promise.resolve({ supported: true, smooth: true, powerEfficient: true, keySystemAccess: null });
        }
    };
    navigator.clipboard = {
        writeText: function() { return Promise.resolve(); },
        readText: function() { return Promise.resolve(''); }
    };

    // -----------------------------------------------------------------------
    // W3C Fullscreen API (Element.requestFullscreen / Document.exitFullscreen)
    // -----------------------------------------------------------------------
    (function() {
        var fullscreenEl = null;
        var savedStyles = new WeakMap();
        var FULLSCREEN_STYLE =
            'position:fixed !important;top:0 !important;left:0 !important;' +
            'right:0 !important;bottom:0 !important;width:100vw !important;' +
            'height:100vh !important;max-width:none !important;max-height:none !important;' +
            'margin:0 !important;z-index:2147483647 !important;background:#000 !important;';

        function notifyNativeFullscreen(enter) {
            if (typeof globalThis.__aurora_fullscreen_change__ === 'function') {
                try { globalThis.__aurora_fullscreen_change__(!!enter); } catch (e) {}
            }
        }

        function fireFullscreenEvents(target, type) {
            var ev = new Event(type, { bubbles: true, cancelable: false, composed: true });
            ev.isTrusted = true;
            try { target.dispatchEvent(ev); } catch (e) {}
            var webkitEv = new Event('webkit' + type, { bubbles: true, cancelable: false, composed: true });
            webkitEv.isTrusted = true;
            try { target.dispatchEvent(webkitEv); } catch (e) {}
        }

        function restoreElementStyle(el) {
            if (!el) return;
            try { el.removeAttribute('data-aurora-fullscreen'); } catch (e) {}
            if (savedStyles.has(el)) {
                var prev = savedStyles.get(el);
                savedStyles.delete(el);
                try {
                    if (prev === null || prev === undefined) el.removeAttribute('style');
                    else el.setAttribute('style', prev);
                } catch (e) {}
            }
        }

        function applyFullscreenStyle(el) {
            var prev = null;
            try { prev = el.getAttribute('style'); } catch (e) {}
            savedStyles.set(el, prev);
            var combined = (prev ? String(prev).replace(/;\s*$/, '') + ';' : '') + FULLSCREEN_STYLE;
            try { el.setAttribute('style', combined); } catch (e) {}
            try { el.setAttribute('data-aurora-fullscreen', '1'); } catch (e) {}
        }

        function currentFullscreenElement() {
            if (fullscreenEl && fullscreenEl.isConnected === false) {
                var stale = fullscreenEl;
                fullscreenEl = null;
                restoreElementStyle(stale);
                notifyNativeFullscreen(false);
            }
            return fullscreenEl;
        }

        function enterFullscreen(el) {
            if (!el || el.nodeType !== 1 || el.isConnected === false) {
                if (el && typeof el.dispatchEvent === 'function') {
                    fireFullscreenEvents(el, 'fullscreenerror');
                }
                return Promise.reject(new TypeError('Fullscreen request denied: element is not connected.'));
            }
            if (fullscreenEl === el) {
                return Promise.resolve();
            }
            if (fullscreenEl) {
                restoreElementStyle(fullscreenEl);
            }
            fullscreenEl = el;
            applyFullscreenStyle(el);
            notifyNativeFullscreen(true);
            return new Promise(function(resolve) {
                queueMicrotask(function() {
                    fireFullscreenEvents(el, 'fullscreenchange');
                    resolve();
                });
            });
        }

        function exitFullscreenInternal(fromWindow) {
            var prev = currentFullscreenElement();
            if (!prev) {
                if (!fromWindow) {
                    return Promise.reject(new TypeError('Document is not in fullscreen mode.'));
                }
                return Promise.resolve();
            }
            fullscreenEl = null;
            restoreElementStyle(prev);
            if (!fromWindow) {
                notifyNativeFullscreen(false);
            }
            var target = prev.isConnected ? prev : document;
            return new Promise(function(resolve) {
                queueMicrotask(function() {
                    fireFullscreenEvents(target, 'fullscreenchange');
                    resolve();
                });
            });
        }

        document.onfullscreenchange = null;
        document.onfullscreenerror = null;
        document.onwebkitfullscreenchange = null;
        document.onwebkitfullscreenerror = null;

        Object.defineProperty(document, 'fullscreenEnabled', {
            get: function() { return true; }, enumerable: true, configurable: true
        });
        Object.defineProperty(document, 'webkitFullscreenEnabled', {
            get: function() { return true; }, enumerable: true, configurable: true
        });
        Object.defineProperty(document, 'fullscreenElement', {
            get: currentFullscreenElement, enumerable: true, configurable: true
        });
        Object.defineProperty(document, 'webkitFullscreenElement', {
            get: currentFullscreenElement, enumerable: true, configurable: true
        });
        Object.defineProperty(document, 'webkitCurrentFullScreenElement', {
            get: currentFullscreenElement, enumerable: true, configurable: true
        });
        Object.defineProperty(document, 'fullscreen', {
            get: function() { return currentFullscreenElement() !== null; }, enumerable: true, configurable: true
        });
        Object.defineProperty(document, 'webkitIsFullScreen', {
            get: function() { return currentFullscreenElement() !== null; }, enumerable: true, configurable: true
        });

        document.exitFullscreen = function() { return exitFullscreenInternal(false); };
        document.webkitExitFullscreen = document.exitFullscreen;
        document.webkitCancelFullScreen = document.exitFullscreen;

        if (globalThis.Element && Element.prototype) {
            Element.prototype.requestFullscreen = function() { return enterFullscreen(this); };
            Element.prototype.webkitRequestFullscreen = Element.prototype.requestFullscreen;
            Element.prototype.webkitRequestFullScreen = Element.prototype.requestFullscreen;
        }

        globalThis.__aurora_exit_fullscreen_from_window__ = function() {
            exitFullscreenInternal(true);
        };
    })();

    // -----------------------------------------------------------------------
    // W3C Media Session API (MediaMetadata + navigator.mediaSession)
    // -----------------------------------------------------------------------
    (function() {
        var VALID_ACTIONS = {
            play: true, pause: true, stop: true,
            seekbackward: true, seekforward: true, seekto: true,
            previoustrack: true, nexttrack: true, skipad: true,
            togglemicrophone: true, togglecamera: true, hangup: true,
            togglecapture: true, enterpictureinpicture: true
        };

        function MediaMetadata(init) {
            init = init || {};
            this.title = init.title !== undefined ? String(init.title) : '';
            this.artist = init.artist !== undefined ? String(init.artist) : '';
            this.album = init.album !== undefined ? String(init.album) : '';
            var art = [];
            if (Array.isArray(init.artwork)) {
                for (var i = 0; i < init.artwork.length; i++) {
                    var item = init.artwork[i];
                    if (item && typeof item === 'object') {
                        art.push({
                            src: item.src !== undefined ? String(item.src) : '',
                            sizes: item.sizes !== undefined ? String(item.sizes) : '',
                            type: item.type !== undefined ? String(item.type) : ''
                        });
                    }
                }
            }
            this.artwork = art;
        }
        globalThis.MediaMetadata = MediaMetadata;

        function MediaSession() {
            this._metadata = null;
            this._playbackState = 'none';
            this._handlers = Object.create(null);
            this._positionState = null;
        }
        Object.defineProperty(MediaSession.prototype, 'metadata', {
            get: function() { return this._metadata; },
            set: function(v) {
                if (v === null || v === undefined) {
                    this._metadata = null;
                    return;
                }
                if (!(v instanceof MediaMetadata)) {
                    throw new TypeError('Failed to set \'metadata\' on \'MediaSession\': value is not a MediaMetadata.');
                }
                this._metadata = v;
            },
            enumerable: true,
            configurable: true
        });
        Object.defineProperty(MediaSession.prototype, 'playbackState', {
            get: function() { return this._playbackState; },
            set: function(v) {
                var s = String(v);
                if (s === 'none' || s === 'paused' || s === 'playing') {
                    this._playbackState = s;
                }
            },
            enumerable: true,
            configurable: true
        });
        MediaSession.prototype.setActionHandler = function(action, handler) {
            var key = String(action);
            if (!VALID_ACTIONS[key]) {
                throw new TypeError('Failed to execute \'setActionHandler\' on \'MediaSession\': invalid action \'' + key + '\'.');
            }
            if (handler === null || handler === undefined) {
                delete this._handlers[key];
                return;
            }
            if (typeof handler !== 'function') {
                throw new TypeError('Failed to execute \'setActionHandler\' on \'MediaSession\': handler is not a function.');
            }
            this._handlers[key] = handler;
        };
        MediaSession.prototype.setPositionState = function(state) {
            if (state === undefined || state === null || (typeof state === 'object' && Object.keys(state).length === 0)) {
                this._positionState = null;
                return;
            }
            var duration = state.duration !== undefined ? Number(state.duration) : Infinity;
            var playbackRate = state.playbackRate !== undefined ? Number(state.playbackRate) : 1.0;
            var position = state.position !== undefined ? Number(state.position) : 0.0;
            if (isNaN(duration) || duration < 0) {
                throw new TypeError('Invalid MediaPositionState duration.');
            }
            if (!isFinite(playbackRate) || playbackRate === 0) {
                throw new TypeError('Invalid MediaPositionState playbackRate.');
            }
            if (!isFinite(position) || position < 0 || position > duration) {
                throw new TypeError('Invalid MediaPositionState position.');
            }
            this._positionState = {
                duration: duration,
                playbackRate: playbackRate,
                position: position
            };
        };
        MediaSession.prototype.setMicrophoneActive = function() {};
        MediaSession.prototype.setCameraActive = function() {};
        globalThis.MediaSession = MediaSession;

        var session = new MediaSession();
        navigator.mediaSession = session;

        function findActiveMediaElement() {
            var fs = document.fullscreenElement;
            if (fs) {
                if (fs.localName === 'video' || fs.localName === 'audio') return fs;
                if (typeof fs.querySelector === 'function') {
                    var inner = fs.querySelector('video, audio');
                    if (inner) return inner;
                }
            }
            var list = document.querySelectorAll ? document.querySelectorAll('video, audio') : [];
            var candidate = null;
            for (var i = 0; i < list.length; i++) {
                var el = list[i];
                if (!el.paused && !el.ended) return el;
                if (!candidate && (el.currentSrc || el.readyState > 0)) candidate = el;
            }
            return candidate || (list.length ? list[0] : null);
        }

        function invokeSessionHandler(name, details) {
            var fn = session._handlers[name];
            if (typeof fn !== 'function') return false;
            try { fn(details || { action: name }); } catch (e) {}
            return true;
        }

        // Dispatches hardware media keys and fallback player shortcuts to
        // navigator.mediaSession handlers first, then directly to the active
        // <video>/<audio> element.
        globalThis.__aurora_trigger_media_action__ = function(action) {
            var media = findActiveMediaElement();
            if (action === 'playpause') {
                var playing = media ? (!media.paused && !media.ended) : (session._playbackState === 'playing');
                var mapped = playing ? 'pause' : 'play';
                if (invokeSessionHandler(mapped, { action: mapped })) return true;
                if (!media) return false;
                if (playing) media.pause();
                else media.play().catch(function() {});
                return true;
            }
            if (action === 'play' || action === 'pause' || action === 'stop'
                || action === 'nexttrack' || action === 'previoustrack') {
                if (invokeSessionHandler(action, { action: action })) return true;
                if (!media) return false;
                if (action === 'play') { media.play().catch(function() {}); return true; }
                if (action === 'pause') { media.pause(); return true; }
                if (action === 'stop') { media.pause(); media.currentTime = 0; return true; }
                return false;
            }
            if (action === 'seekbackward' || action === 'seekforward'
                || action === 'seekbackward10' || action === 'seekforward10') {
                var offset = (action === 'seekbackward10' || action === 'seekforward10') ? 10 : 5;
                var sessionAction = action.indexOf('backward') >= 0 ? 'seekbackward' : 'seekforward';
                if (invokeSessionHandler(sessionAction, { action: sessionAction, seekOffset: offset })) return true;
                if (!media) return false;
                var delta = sessionAction === 'seekbackward' ? -offset : offset;
                var next = Math.max(0, (media.currentTime || 0) + delta);
                if (isFinite(media.duration) && media.duration >= 0) {
                    next = Math.min(next, media.duration);
                }
                media.currentTime = next;
                return true;
            }
            if (action === 'mute') {
                if (!media) return false;
                media.muted = !media.muted;
                return true;
            }
            if (action === 'volumeup' || action === 'volumedown') {
                if (!media) return false;
                var step = action === 'volumeup' ? 0.05 : -0.05;
                var vol = Math.max(0, Math.min(1, (media.volume || 0) + step));
                media.volume = Math.round(vol * 100) / 100;
                if (vol > 0 && media.muted) media.muted = false;
                return true;
            }
            if (action === 'fullscreen') {
                if (document.fullscreenElement) {
                    document.exitFullscreen().catch(function() {});
                    return true;
                }
                if (!media) return false;
                var target = media.closest ? (media.closest('.html5-video-player') || media) : media;
                if (typeof target.requestFullscreen === 'function') {
                    target.requestFullscreen().catch(function() {});
                    return true;
                }
                return false;
            }
            return false;
        };
    })();
    navigator.serviceWorker = {
        register: function() { return Promise.reject(new Error('no service worker support')); },
        getRegistration: function() { return Promise.resolve(undefined); },
        getRegistrations: function() { return Promise.resolve([]); },
        addEventListener: function() {}, removeEventListener: function() {},
        controller: null,
        ready: new Promise(function() {})
    };

    // Wire the customElements registry (custom_elements.js) to the document:
    // patch createElement for upgrades and prime elements already in the tree.
    if (typeof globalThis.__aurora_init_custom_elements__ === 'function') {
        globalThis.__aurora_init_custom_elements__();
    }
    if (globalThis.customElements && document.documentElement) {
        customElements.upgrade(document.documentElement);
    }

    // CSSStyleSheet & document.styleSheets / adoptedStyleSheets polyfills
    (function() {
        function CSSStyleSheet(ownerNode) {
            this.ownerNode = ownerNode || null;
            this.cssRules = [];
            this.disabled = false;
            this.href = null;
            this.media = {
                mediaText: '',
                length: 0,
                item: function() { return null; },
                appendMedium: function() {},
                deleteMedium: function() {}
            };
            this.title = '';
            this.type = 'text/css';
        }
        CSSStyleSheet.prototype.insertRule = function(rule, index) {
            var rules = this.cssRules;
            index = index === undefined ? 0 : index;
            if (index < 0 || index > rules.length) {
                throw new DOMException('Index out of range', 'IndexSizeError');
            }
            var ruleObj = {
                cssText: rule,
                parentStyleSheet: this,
                parentRule: null,
                selectorText: '',
                style: {
                    cssText: '',
                    getPropertyValue: function() { return ''; },
                    setProperty: function() {},
                    removeProperty: function() {}
                }
            };
            var parts = rule.split('{');
            if (parts.length >= 2) {
                ruleObj.selectorText = parts[0].trim();
                ruleObj.style.cssText = parts[1].split('}')[0].trim();
            }
            rules.splice(index, 0, ruleObj);
            return index;
        };
        CSSStyleSheet.prototype.deleteRule = function(index) {
            var rules = this.cssRules;
            if (index < 0 || index >= rules.length) {
                throw new DOMException('Index out of range', 'IndexSizeError');
            }
            rules.splice(index, 1);
        };
        CSSStyleSheet.prototype.replace = function(text) {
            var self = this;
            return new Promise(function(resolve) {
                self.replaceSync(text);
                resolve(self);
            });
        };
        CSSStyleSheet.prototype.replaceSync = function(text) {
            this.cssRules = [];
            var self = this;
            var rules = text.split('}');
            rules.forEach(function(r) {
                r = r.trim();
                if (r) {
                    try {
                        self.insertRule(r + '}', self.cssRules.length);
                    } catch (e) {}
                }
            });
        };
        globalThis.CSSStyleSheet = CSSStyleSheet;

        var styleSheetsCache = new WeakMap();
        function getOrCreateSheet(el) {
            if (styleSheetsCache.has(el)) {
                return styleSheetsCache.get(el);
            }
            var sheet = new CSSStyleSheet(el);
            if (el.localName === 'style') {
                sheet.replaceSync(el.textContent || '');
            } else if (el.localName === 'link') {
                sheet.href = el.getAttribute('href');
            }
            styleSheetsCache.set(el, sheet);
            return sheet;
        }

        Object.defineProperty(globalThis.Element.prototype, 'sheet', {
            get: function() {
                var tag = this.localName || '';
                if (tag === 'style' || tag === 'link') {
                    return getOrCreateSheet(this);
                }
                return undefined;
            },
            configurable: true
        });

        Object.defineProperty(document, 'styleSheets', {
            get: function() {
                var list = [];
                var styles = document.querySelectorAll('style, link[rel="stylesheet"]');
                for (var i = 0; i < styles.length; i++) {
                    list.push(getOrCreateSheet(styles[i]));
                }
                list.item = function(index) { return this[index]; };
                return list;
            },
            configurable: true
        });

        var adoptedSheetsMap = new WeakMap();
        function getAdoptedStyleSheets(node) {
            if (!adoptedSheetsMap.has(node)) {
                adoptedSheetsMap.set(node, []);
            }
            return adoptedSheetsMap.get(node);
        }
        function setAdoptedStyleSheets(node, value) {
            adoptedSheetsMap.set(node, Array.from(value || []));
        }
        if (globalThis.Document) {
            Object.defineProperty(Document.prototype, 'adoptedStyleSheets', {
                get: function() { return getAdoptedStyleSheets(this); },
                set: function(v) { setAdoptedStyleSheets(this, v); },
                configurable: true
            });
        }
        var targetProto = globalThis.DocumentFragment
            ? DocumentFragment.prototype
            : (globalThis.ShadowRoot ? ShadowRoot.prototype : null);
        if (targetProto && typeof targetProto.Y !== 'function') {
            Object.defineProperty(targetProto, 'Y', {
                value: function() {},
                configurable: true,
                writable: true
            });
        }
        if (globalThis.ShadowRoot) {
            Object.defineProperty(ShadowRoot.prototype, 'adoptedStyleSheets', {
                get: function() { return getAdoptedStyleSheets(this); },
                set: function(v) { setAdoptedStyleSheets(this, v); },
                configurable: true
            });
        }
    })();
})();

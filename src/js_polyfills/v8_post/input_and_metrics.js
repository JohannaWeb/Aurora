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

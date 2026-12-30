    function elementTarget(node) {
        var target = node;
        while (target && target.nodeType !== 1) {
            target = target.parentNode || (target.nodeType === 11 ? target.host : null);
        }
        return (target && typeof target.dispatchEvent === 'function') ? target : null;
    }

    function firePointerMouseEvent(target, Ctor, type, clientX, clientY, buttons, modifiers, clicks) {
        var init = {
            bubbles: true, cancelable: true, composed: true, view: window,
            detail: clicks || 0, clientX: clientX, clientY: clientY, button: 0, buttons: buttons,
            shiftKey: !!(modifiers & 1), ctrlKey: !!(modifiers & 2),
            altKey: !!(modifiers & 4), metaKey: !!(modifiers & 8)
        };
        if (Ctor === globalThis.PointerEvent) {
            init.pointerId = 1; init.pointerType = 'mouse'; init.isPrimary = true;
            init.width = 1; init.height = 1; init.pressure = buttons ? 0.5 : 0;
        }
        var event = __aurora.__aurora_trust_event__(new Ctor(type, init));
        return target.dispatchEvent(event);
    }

    function dispatchMouseDown(target, clientX, clientY, modifiers, clicks) {
        var Pointer = globalThis.PointerEvent || globalThis.MouseEvent;
        firePointerMouseEvent(target, Pointer, 'pointerdown', clientX, clientY, 1, modifiers);
        // mousedown's default action moves focus to the clicked element (or
        // its nearest focusable ancestor), or clears it, and the caret.
        if (firePointerMouseEvent(target, MouseEvent, 'mousedown', clientX, clientY, 1, modifiers, clicks)
            && typeof __aurora.__aurora_focus_from_click__ === 'function') {
            __aurora.__aurora_focus_from_click__(target, clientX, clientY, modifiers, clicks);
        }
    }

    function dispatchMouseUpAndClick(releaseTarget, clickTarget, clientX, clientY, modifiers, clicks) {
        var Pointer = globalThis.PointerEvent || globalThis.MouseEvent;
        if (releaseTarget) {
            firePointerMouseEvent(releaseTarget, Pointer, 'pointerup', clientX, clientY, 0, modifiers);
            firePointerMouseEvent(releaseTarget, MouseEvent, 'mouseup', clientX, clientY, 0, modifiers, clicks);
        }
        if (!clickTarget) return true;
        var allowed = firePointerMouseEvent(clickTarget, MouseEvent, 'click', clientX, clientY, 0, modifiers, clicks);
        if (allowed && typeof __aurora.__aurora_activate__ === 'function') {
            __aurora.__aurora_activate__(clickTarget);
        }
        if (clicks === 2) {
            firePointerMouseEvent(clickTarget, MouseEvent, 'dblclick', clientX, clientY, 0, modifiers, 2);
        }
        return allowed;
    }

    __aurora.__aurora_dispatch_mouse_down__ = function(node, clientX, clientY, modifiers, clicks) {
        var target = elementTarget(node);
        if (!target) return;
        dispatchMouseDown(target, clientX, clientY, modifiers || 0, clicks);
    };

    __aurora.__aurora_dispatch_mouse_up__ = function(releaseNode, clickNode, clientX, clientY, modifiers, clicks) {
        var releaseTarget = elementTarget(releaseNode);
        var clickTarget = elementTarget(clickNode);
        dispatchMouseUpAndClick(releaseTarget, clickTarget, clientX, clientY, modifiers || 0, clicks);
    };

    // A trusted primary-button click from the window (V8Runtime::dispatch_click):
    // pointer and mouse down/up, then click, at the element that was hit. A
    // hit on a text node targets its parent element. Returns whether click's
    // default action is still allowed.
    __aurora.__aurora_dispatch_click__ = function(node, clientX, clientY) {
        var target = elementTarget(node);
        if (!target) return true;
        dispatchMouseDown(target, clientX, clientY, 0, 1);
        return dispatchMouseUpAndClick(target, target, clientX, clientY, 0, 1);
    };

    // An image or script finished loading (`loaded` 1) or failed (0).
    __aurora.__aurora_fire_load_event__ = function(el, loaded) {
        var type = loaded ? 'load' : 'error';
        var event = new Event(type, { bubbles: false, cancelable: false });
        __aurora.__aurora_trust_event__(event);
        el.dispatchEvent(event);
    };

    function performElementClick() {
        if (this.hasAttribute && this.hasAttribute('disabled')) return;
        var event = new MouseEvent('click', {
            bubbles: true, cancelable: true, composed: true, view: window, button: 0
        });
        if (typeof this.dispatchEvent === 'function'
            && this.dispatchEvent(event)
            && typeof __aurora.__aurora_activate__ === 'function') {
            __aurora.__aurora_activate__(this);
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
    // <https://drafts.csswg.org/web-animations-1/#extensions-to-the-document-interface>
    var documentTimeline = { currentTime: 0 };
    Object.defineProperty(Document.prototype, 'timeline', {
        get: Object.getOwnPropertyDescriptor({ get timeline() { return documentTimeline; } }, 'timeline').get,
        enumerable: true, configurable: true
    });

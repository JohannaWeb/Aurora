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
            if (typeof __aurora.__aurora_fullscreen_change__ === 'function') {
                try { __aurora.__aurora_fullscreen_change__(!!enter); } catch (e) {}
            }
        }

        function fireFullscreenEvents(target, type) {
            var ev = new Event(type, { bubbles: true, cancelable: false, composed: true });
            __aurora.__aurora_trust_event__(ev);
            try { target.dispatchEvent(ev); } catch (e) {}
            var webkitEv = new Event('webkit' + type, { bubbles: true, cancelable: false, composed: true });
            __aurora.__aurora_trust_event__(webkitEv);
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

        // <https://fullscreen.spec.whatwg.org/#api>: Document members, on
        // Document.prototype with named accessors and methods.
        var fullscreenHandlers = new WeakMap();
        function defineDocumentGetter(name, get) {
            var named = Object.getOwnPropertyDescriptor({ get [name]() { return get.call(this); } }, name).get;
            Object.defineProperty(Document.prototype, name, { get: named, enumerable: true, configurable: true });
        }
        ['onfullscreenchange', 'onfullscreenerror', 'onwebkitfullscreenchange',
         'onwebkitfullscreenerror'].forEach(function(name) {
            var d = Object.getOwnPropertyDescriptor({
                get [name]() {
                    var handlers = fullscreenHandlers.get(this);
                    return handlers && typeof handlers[name] === 'function' ? handlers[name] : null;
                },
                set [name](value) {
                    var handlers = fullscreenHandlers.get(this);
                    if (!handlers) fullscreenHandlers.set(this, handlers = Object.create(null));
                    handlers[name] = typeof value === 'function' ? value : null;
                }
            }, name);
            Object.defineProperty(Document.prototype, name,
                { get: d.get, set: d.set, enumerable: true, configurable: true });
        });
        defineDocumentGetter('fullscreenEnabled', function() { return true; });
        defineDocumentGetter('webkitFullscreenEnabled', function() { return true; });
        defineDocumentGetter('fullscreenElement', currentFullscreenElement);
        defineDocumentGetter('webkitFullscreenElement', currentFullscreenElement);
        defineDocumentGetter('webkitCurrentFullScreenElement', currentFullscreenElement);
        defineDocumentGetter('fullscreen', function() { return currentFullscreenElement() !== null; });
        defineDocumentGetter('webkitIsFullScreen', function() { return currentFullscreenElement() !== null; });
        defineDocumentMethods({
            exitFullscreen: function exitFullscreen() { return exitFullscreenInternal(false); },
            webkitExitFullscreen: function webkitExitFullscreen() { return exitFullscreenInternal(false); },
            webkitCancelFullScreen: function webkitCancelFullScreen() { return exitFullscreenInternal(false); }
        });

        if (globalThis.Element && Element.prototype) {
            Element.prototype.requestFullscreen = function() { return enterFullscreen(this); };
            Element.prototype.webkitRequestFullscreen = Element.prototype.requestFullscreen;
            Element.prototype.webkitRequestFullScreen = Element.prototype.requestFullscreen;
        }

        __aurora.__aurora_exit_fullscreen_from_window__ = function() {
            exitFullscreenInternal(true);
        };
    })();

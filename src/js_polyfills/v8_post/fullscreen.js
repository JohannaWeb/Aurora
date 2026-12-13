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

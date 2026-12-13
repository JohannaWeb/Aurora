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

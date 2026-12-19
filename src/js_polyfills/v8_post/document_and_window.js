    // readyState, currentScript, visibility, encoding and scrollingElement
    // are native (dom_impl/document_state.rs).
    defineDocumentMethods({
        getElementsByName: function getElementsByName(name) {
            return document.querySelectorAll('[name="' + String(name) + '"]');
        },
        write: function write() {},
        writeln: function writeln() {},
        open: function open() { return document; },
        close: function close() {},
        execCommand: function execCommand(commandId) { return false; },
        hasFocus: function hasFocus() { return false; },
        getSelection: function getSelection() { return null; }
    });
    var documentImplementation = {
        hasFeature: function() { return true; },
        createHTMLDocument: function() { return document; },
        createDocumentType: function() { return null; }
    };
    Object.defineProperty(Document.prototype, 'implementation', {
        get: Object.getOwnPropertyDescriptor({ get implementation() { return documentImplementation; } },
            'implementation').get,
        enumerable: true, configurable: true
    });

    // StyleSheetList and CSSStyleSheet wiring.
    (function() {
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

    var documentFonts = {
        ready: Promise.resolve(),
        load: function() { return Promise.resolve([]); },
        check: function() { return true; },
        addEventListener: function() {}, removeEventListener: function() {}
    };
    // <https://drafts.csswg.org/css-font-loading/#font-face-source>
    Object.defineProperty(Document.prototype, 'fonts', {
        get: Object.getOwnPropertyDescriptor({ get fonts() { return documentFonts; } }, 'fonts').get,
        enumerable: true, configurable: true
    });

    // The viewport's scroll position, shared with the window (CSSOM View).
    (function() {
        function position(index) {
            var v = typeof __aurora.__aurora_view__ === 'function' ? __aurora.__aurora_view__() : null;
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
            __aurora.__aurora_scroll_to__(to[0], to[1]);
        }
        globalThis.scrollTo = scrollTo;
        globalThis.scroll = scrollTo;
        globalThis.scrollBy = function scrollBy() {
            var to = target(arguments, true);
            __aurora.__aurora_scroll_to__(to[0], to[1]);
        };
        __aurora.__aurora_fire_scroll_event__ = function() {
            var event = new Event('scroll', { bubbles: true, cancelable: false });
            __aurora.__aurora_trust_event__(event);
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
            if (typeof __aurora.__aurora_navigate__ === 'function') {
                __aurora.__aurora_navigate__(next.href);
            }
        } catch (e) {}
        return null;
    };
    globalThis.close = function() {};
    globalThis.focus = function() {};
    globalThis.blur = function() {};
    globalThis.confirm = function() { return false; };
    globalThis.prompt = function() { return null; };
    __aurora.__aurora_deliver_message__ = function(type, data, origin, source) {
        var event = new MessageEvent(type, { data: data, origin: origin, source: source, ports: [] });
        __aurora.__aurora_trust_event__(event);
        globalThis.dispatchEvent(event);
    };
    __aurora.__aurora_iframe_readiness__ = function(type) {
        var isDocumentEvent = type === 'DOMContentLoaded';
        var event = new Event(type, { bubbles: isDocumentEvent });
        __aurora.__aurora_trust_event__(event);
        (isDocumentEvent ? document : globalThis).dispatchEvent(event);
    };
    globalThis.getSelection = function() { return null; };
    globalThis.reportError = function() {};

    // Navigator members not yet on the native Navigator.prototype.
    navigator.clipboard = {
        writeText: function() { return Promise.resolve(); },
        readText: function() { return Promise.resolve(''); }
    };

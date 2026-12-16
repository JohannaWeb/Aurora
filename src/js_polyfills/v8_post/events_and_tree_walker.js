// V8-only shims that depend on the shared polyfills (Event from
// event_constructors.js, the customElements registry) and on `document`
// already being installed. Runs last in the V8 bootstrap.
(function() {
    if (globalThis.DOMTokenList && typeof Symbol === 'function' && Symbol.iterator) {
        DOMTokenList.prototype[Symbol.iterator] = Array.prototype[Symbol.iterator];
    }
    // Script-defined Document members go on Document.prototype, as a real
    // document's do, with their WebIDL lengths: documents carry no own
    // properties for them.
    function defineDocumentMethods(methods, lengths) {
        Object.keys(methods).forEach(function(name) {
            var method = methods[name];
            if (lengths && name in lengths) {
                Object.defineProperty(method, 'length', { value: lengths[name], configurable: true });
            }
            Object.defineProperty(Document.prototype, name, {
                value: method, writable: true, enumerable: true, configurable: true
            });
        });
    }
    var documentMethods = {};

    // Document factory and convenience shims over the native bridge.
    documentMethods.createElementNS = function createElementNS(ns, tag) {
        var el = document.createElement(tag);
        var namespace = String(ns || '');
        if (/svg/i.test(namespace)) {
            try { el.namespaceURI = namespace; } catch (e) {}
            try { Object.setPrototypeOf(el, SVGElement.prototype); } catch (e) {}
        }
        return el;
    };
    // document.createComment is native (real Comment nodes, nodeType 8).
    documentMethods.createDocumentFragment = function createDocumentFragment() {
        var fragment = document.createElement('#document-fragment');
        if (typeof __aurora.__aurora_track_fragment__ === 'function') {
            try { __aurora.__aurora_track_fragment__(fragment); } catch (e) {}
        }
        return fragment;
    };
    documentMethods.importNode = function importNode(node, deep) {
        return node && typeof node.cloneNode === 'function' ? node.cloneNode(deep) : null;
    };
    documentMethods.adoptNode = function adoptNode(node) { return node; };
    documentMethods.createEvent = function createEvent(kind) {
        var Ctor = globalThis[kind] || globalThis.Event;
        return new Ctor('');
    };
    documentMethods.createRange = function createRange() {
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
    documentMethods.createTreeWalker = function createTreeWalker(root, whatToShow, filter) {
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
    documentMethods.createNodeIterator = function createNodeIterator(root, whatToShow, filter) {
        var walker = documentMethods.createTreeWalker(root, whatToShow, filter);
        return { root: root, nextNode: function() { return walker.nextNode(); }, previousNode: function() { return null; }, detach: function() {} };
    };
    defineDocumentMethods(documentMethods, { importNode: 1, createTreeWalker: 1, createNodeIterator: 1 });


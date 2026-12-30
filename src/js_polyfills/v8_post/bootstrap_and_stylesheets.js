    // Wire the customElements registry (custom_elements.js) to the document:
    // patch createElement for upgrades and prime elements already in the tree.
    if (typeof __aurora.__aurora_init_custom_elements__ === 'function') {
        __aurora.__aurora_init_custom_elements__();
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
                __proto__: CSSStyleRule.prototype,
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

        // <https://drafts.csswg.org/cssom/#extensions-to-the-document-or-shadow-root-interface>
        Object.defineProperty(Document.prototype, 'styleSheets', {
            get: Object.getOwnPropertyDescriptor({ get styleSheets() {
                var list = [];
                var styles = document.querySelectorAll('style, link[rel="stylesheet"]');
                for (var i = 0; i < styles.length; i++) {
                    list.push(getOrCreateSheet(styles[i]));
                }
                list.item = function(index) { return this[index]; };
                return list;
            } }, 'styleSheets').get,
            enumerable: true,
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

            function findStampedId(host, id) {
                function ensureEventMethods(node) {
                    if (node && typeof node.addEventListener !== 'function' && globalThis.EventTarget) {
                        try {
                            node.addEventListener = EventTarget.prototype.addEventListener;
                            node.removeEventListener = EventTarget.prototype.removeEventListener;
                            node.dispatchEvent = EventTarget.prototype.dispatchEvent;
                        } catch (e) {}
                    }
                    return node;
                }
                if (!host) return undefined;
                try {
                    if (host.$ && host.$[id]) return ensureEventMethods(host.$[id]);
                } catch (e) {}
                var root = null;
                try { root = host.root || host.shadowRoot || host.__shady_shadowRoot || null; } catch (e) {}
                if (root && typeof root.querySelector === 'function') {
                    try {
                        var found = root.querySelector('#' + cssEscapeId(id));
                        if (found) return ensureEventMethods(found);
                    } catch (e) {
                        try {
                            var quoted = root.querySelector('[id="' + cssEscapeId(id) + '"]');
                            if (quoted) return ensureEventMethods(quoted);
                        } catch (e2) {}
                    }
                }
                if (typeof host.querySelector === 'function') {
                    try {
                        var light = host.querySelector('#' + cssEscapeId(id));
                        if (light) return ensureEventMethods(light);
                    } catch (e3) {}
                }
                return undefined;
            }

            function installTemplateIdAccessors(ctor, template) {
                if (!ctor || !ctor.prototype || !template || !template.content) return;
                var seen = ctor.__aurora_template_id_accessors__;
                if (!seen) {
                    seen = Object.create(null);
                    try {
                        Object.defineProperty(ctor, '__aurora_template_id_accessors__', {
                            value: seen,
                            configurable: true
                        });
                    } catch (e) {
                        ctor.__aurora_template_id_accessors__ = seen;
                    }
                }
                var nodes = [];
                try {
                    var all = template.content.querySelectorAll('*');
                    for (var i = 0; i < all.length; i++) nodes.push(all[i]);
                } catch (e) {
                    return;
                }
                function install(name, id) {
                    var existing = Object.getOwnPropertyDescriptor(ctor.prototype, name);
                    if (!name) return;
                    if (seen[name] && !(existing && existing.get && existing.get.__aurora_template_id_getter__)) return;
                    if (existing && existing.get !== undefined && !existing.get.__aurora_template_id_getter__) return;
                    seen[name] = true;
                    var getter = function() { return findStampedId(this, id); };
                    try {
                        Object.defineProperty(getter, '__aurora_template_id_getter__', {
                            value: true,
                            configurable: true
                        });
                    } catch (e) {
                        getter.__aurora_template_id_getter__ = true;
                    }
                    try {
                        Object.defineProperty(ctor.prototype, name, {
                            configurable: true,
                            enumerable: false,
                            get: getter,
                            set: function(value) {
                                Object.defineProperty(this, name, {
                                    configurable: true,
                                    enumerable: false,
                                    writable: true,
                                    value: value
                                });
                            }
                        });
                    } catch (e) {}
                }
                for (var n = 0; n < nodes.length; n++) {
                    var id = getElementId(nodes[n]);
                    if (!id) continue;
                    install(id, id);
                    var camel = camelCaseId(id);
                    if (camel !== id) install(camel, id);
                }
            }

            function installInstanceTemplateIdAccessors(el, ctor) {
                if (!el || !ctor) return;
                var template = null;
                // Polymer's `static get template` caches its answer as an own
                // `_template` on the class. Read before the class finalizes,
                // that answer is `undefined` and sticks, so the element never
                // stamps. Undo a cache this read created, as the define-time
                // trace does.
                var hadOwnTemplate = Object.prototype.hasOwnProperty.call(ctor, '_template');
                try { template = ctor.template || null; } catch (e) {}
                if (!hadOwnTemplate && !template && Object.prototype.hasOwnProperty.call(ctor, '_template')) {
                    try { delete ctor._template; } catch (e) {}
                }
                if (!template) {
                    try { template = el._template || null; } catch (e2) {}
                }
                if (!template || !template.content || typeof template.content.querySelectorAll !== 'function') return;
                var nodes = [];
                try {
                    var all = template.content.querySelectorAll('*');
                    for (var i = 0; i < all.length; i++) nodes.push(all[i]);
                } catch (e) {
                    return;
                }
                function install(name, id) {
                    if (!name) return;
                    var existing = null;
                    try { existing = Object.getOwnPropertyDescriptor(el, name); } catch (e) {}
                    if (existing && existing.configurable === false) return;
                    try {
                        Object.defineProperty(el, name, {
                            configurable: true,
                            enumerable: false,
                            get: function() { return findStampedId(this, id); },
                            set: function(value) {
                                Object.defineProperty(this, name, {
                                    configurable: true,
                                    enumerable: false,
                                    writable: true,
                                    value: value
                                });
                            }
                        });
                    } catch (e) {}
                }
                for (var n = 0; n < nodes.length; n++) {
                    var id = getElementId(nodes[n]);
                    if (!id) continue;
                    install(id, id);
                    var camel = camelCaseId(id);
                    if (camel !== id) install(camel, id);
                }
            }

            function findTemplateForDomModule(el) {
                if (!el) return null;
                try {
                    if (el.__aurora_template__) return el.__aurora_template__;
                } catch (e) {}

                var tpl = null;
                try {
                    if (typeof el.querySelector === 'function') {
                        tpl = el.querySelector('template');
                    }
                } catch (e) {}

                if (!tpl) {
                    try {
                        if (el.content && el.content.nodeType === 11) {
                            tpl = el.content;
                        }
                    } catch (e) {}
                }

                if (tpl) {
                    try { el.__aurora_template__ = tpl; } catch (e) {}
                }
                return tpl;
            }

            function registerDomModule(el) {
                var id = getElementId(el);
                if (!id) return null;
                var tpl = findTemplateForDomModule(el);
                if (!tpl) return null;
                domModules[id] = tpl;
                if (__aurora.__aurora_debug_youtube__ && debugProbeName(id)) {
                    trace('dom-module registered ' + id +
                        ' template=' + (!!tpl) +
                        ' content=' + (!!(tpl && tpl.content)) +
                        ' contentKids=' + (tpl && tpl.content && tpl.content.childNodes ? tpl.content.childNodes.length : '?'));
                }
                return tpl;
            }

            var probedTemplateBuild = false;

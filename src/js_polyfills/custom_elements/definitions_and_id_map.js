            function getDefinition(nameOrCtor) {
                if (!nameOrCtor) return null;
                if (typeof nameOrCtor === 'string') {
                    return registry[nameOrCtor] || null;
                }
                if (typeof nameOrCtor === 'function') {
                    var tagName = nameOrCtor.__aurora_ce_name__;
                    return tagName ? registry[tagName] || null : null;
                }
                return null;
            }

            function ensureDefinitionMetadata(name, ctor) {
                var existing = registry[name];
                if (existing) {
                    existing.ctor = ctor;
                    return existing;
                }
                var definition = { name: name, ctor: ctor };
                registry[name] = definition;
                return definition;
            }

            function attachDefinitionMetadata(target, definition) {
                if (!target || !definition) return;
                try {
                    Object.defineProperty(target, '__aurora_ce_definition__', {
                        value: definition,
                        configurable: true,
                        writable: true
                    });
                } catch (e) {
                    target.__aurora_ce_definition__ = definition;
                }
                if (definition.name) {
                    try {
                        Object.defineProperty(target, '__aurora_ce_name__', {
                            value: definition.name,
                            configurable: true,
                            writable: true
                        });
                    } catch (e) {
                        target.__aurora_ce_name__ = definition.name;
                    }
                }
                if (definition.ctor) {
                    try {
                        Object.defineProperty(target, '__aurora_ce_ctor__', {
                            value: definition.ctor,
                            configurable: true,
                            writable: true
                        });
                    } catch (e) {
                        target.__aurora_ce_ctor__ = definition.ctor;
                    }
                }
            }

            function installTemplateAccessor(name, ctor) {
                if (!ctor || ctor.__aurora_template_accessor__) return;
                var definition = ensureDefinitionMetadata(name, ctor);
                var descriptor = Object.getOwnPropertyDescriptor(ctor, 'template');
                if (!descriptor) {
                    // If the framework already provides a static `template`
                    // somewhere on the constructor chain (Polymer 3's
                    // ElementMixin getter, kevlar base classes), leave it
                    // alone. Shadowing it breaks resolution order, and even
                    // reading it early poisons Polymer's own-property
                    // `_template` cache before templates are wired up.
                    var parent = Object.getPrototypeOf(ctor);
                    while (parent && parent !== Function.prototype) {
                        if (Object.getOwnPropertyDescriptor(parent, 'template')) return;
                        parent = Object.getPrototypeOf(parent);
                    }
                }
                var originalGetter = descriptor && descriptor.get;
                var originalValue = descriptor && hasOwn.call(descriptor, 'value')
                    ? descriptor.value
                    : undefined;
                var ownTemplate = originalValue;

                try {
                    Object.defineProperty(ctor, 'template', {
                        configurable: true,
                        enumerable: descriptor ? descriptor.enumerable : false,
                        get: function() {
                            var template = ownTemplate;
                            if (!template && originalGetter) {
                                try {
                                    template = originalGetter.call(this);
                                } catch (e) {
                                    if (globalThis.__aurora_debug_youtube__ && debugProbeName(definition.name)) {
                                        traceError('template own-getter ' + definition.name, e);
                                    }
                                    template = null;
                                }
                            }
                            if (!template) {
                                // Defer to an inherited static `template`
                                // (Polymer 3's ElementMixin getter, or kevlar
                                // bundles assigning one on a base class)
                                // before the dom-module fallback. Resolved at
                                // get time because frameworks assign it
                                // lazily, after customElements.define.
                                var parent = Object.getPrototypeOf(this || ctor);
                                while (parent && parent !== Function.prototype) {
                                    var inherited = Object.getOwnPropertyDescriptor(parent, 'template');
                                    if (inherited) {
                                        try {
                                            template = inherited.get
                                                ? inherited.get.call(this)
                                                : inherited.value;
                                        } catch (e) {
                                            if (globalThis.__aurora_debug_youtube__ && debugProbeName(definition.name)) {
                                                traceError('template inherited-getter ' + definition.name, e);
                                            }
                                            template = null;
                                        }
                                        break;
                                    }
                                    parent = Object.getPrototypeOf(parent);
                                }
                            }
                            if (template) {
                                var shimId = definition.name || '';
                                if (shimId && !shimmedStyleScopes[shimId]) {
                                    try { shimDomModuleStyles(shimId, template); } catch (e) {}
                                }
                                installTemplateIdAccessors(ctor, template);
                                return template;
                            }
                            var moduleId = definition.name || (this && this.is) || '';
                            if (moduleId && domModules[moduleId]) {
                                if (!shimmedStyleScopes[moduleId]) {
                                    try { shimDomModuleStyles(moduleId, domModules[moduleId]); } catch (e) {}
                                }
                                installTemplateIdAccessors(ctor, domModules[moduleId]);
                                return domModules[moduleId];
                            }
                            return null;
                        },
                        set: function(value) {
                            ownTemplate = value;
                        }
                    });
                    ctor.__aurora_template_accessor__ = true;
                } catch (e) {
                    // If the property is not configurable, leave the original in place.
                }

                if (!hasOwn.call(ctor, 'is')) {
                    try {
                        Object.defineProperty(ctor, 'is', {
                            configurable: true,
                            enumerable: false,
                            get: function() {
                                return definition.name;
                            }
                        });
                    } catch (e) {}
                }

                attachDefinitionMetadata(ctor, definition);
                if (ctor.prototype && typeof ctor.prototype === 'object') {
                    try {
                        Object.defineProperty(ctor.prototype, 'constructor', {
                            value: ctor,
                            configurable: true,
                            writable: true
                        });
                    } catch (e) {}
                    attachDefinitionMetadata(ctor.prototype, definition);
                }
            }

            function rebuildPolymerIdMap(el) {
                if (!el || el.nodeType !== 1) return;
                var root = null;
                try { root = el.root || el.shadowRoot || el.__shady_shadowRoot || null; } catch (e) {}
                var map = el.$ && typeof el.$ === 'object' ? el.$ : {};
                var nodes = [];
                function collectIds(from) {
                    if (!from || typeof from.querySelectorAll !== 'function') return;
                    suppressTrackedConnect++;
                    try {
                        var all = from.querySelectorAll('*');
                        for (var i = 0; i < all.length; i++) nodes.push(all[i]);
                    } catch (e) {
                    } finally {
                        suppressTrackedConnect--;
                    }
                }
                function installAlias(name, child) {
                    if (!name) return;
                    var currentValue;
                    var ownDescriptor = null;
                    var shouldInstall = !(name in el);
                    try { ownDescriptor = Object.getOwnPropertyDescriptor(el, name); } catch (e) {}
                    if (!shouldInstall) {
                        try {
                            currentValue = el[name];
                            shouldInstall = currentValue == null;
                        } catch (e) {}
                    }
                    if (!shouldInstall) return;
                    if (ownDescriptor && ownDescriptor.configurable) {
                        try { delete el[name]; } catch (e) {}
                    }
                    try {
                        Object.defineProperty(el, name, {
                            configurable: true,
                            enumerable: false,
                            writable: true,
                            value: child
                        });
                    } catch (e) {
                        try { el[name] = child; } catch (e2) {}
                        try {
                            if (el[name] == null) {
                                Object.defineProperty(el, '__aurora_id_alias_' + name, {
                                    configurable: true,
                                    enumerable: false,
                                    writable: true,
                                    value: child
                                });
                            }
                        } catch (e3) {}
                    }
                }
                collectIds(root);
                // Some Polymer components stamp into the host/light subtree
                // before `root` is exposed. The id contract still needs to be
                // available by `ready()`, so use the host subtree as a fallback.
                collectIds(el);
                try {
                    if (root && root.nodeType === 1) nodes.push(root);
                } catch (e) {}
                if (!nodes.length) return;
                for (var n = 0; n < nodes.length; n++) {
                    var child = nodes[n];
                    var id = getElementId(child);
                    if (!id) continue;
                    if (typeof child.addEventListener !== 'function' && globalThis.EventTarget) {
                        try {
                            child.addEventListener = EventTarget.prototype.addEventListener;
                            child.removeEventListener = EventTarget.prototype.removeEventListener;
                            child.dispatchEvent = EventTarget.prototype.dispatchEvent;
                        } catch (e) {}
                    }
                    map[id] = child;
                    installAlias(id, child);
                    var camel = camelCaseId(id);
                    if (camel !== id) installAlias(camel, child);
                }
                try { el.$ = map; } catch (e) {}
                if (globalThis.__aurora_debug_youtube__ && (el.localName === 'ytd-app' || el.localName === 'tp-yt-app-drawer')) {
                    try { trace('id-map ' + el.localName + ' keys=' + Object.keys(map).join(',')); } catch (e) {}
                }
            }

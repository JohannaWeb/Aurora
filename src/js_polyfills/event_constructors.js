        (function() {
            // Subclasses initialize through this captured reference, never
            // through `globalThis.Event`: ShadyDOM replaces window.Event with a
            // wrapper that returns a fresh object, so `globalThis.Event.call(this)`
            // would put type/bubbles on that throwaway object instead of `this`.
            // An event's state lives in this engine-private map, and its
            // members are accessors on Event.prototype, as in Chrome: events
            // carry no own properties but `isTrusted`, which is
            // [LegacyUnforgeable]. Dispatch reaches the state through
            // `__aurora_event_state__`; engine code marks the events it fires
            // through `__aurora_trust_event__`.
            var eventStates = new WeakMap();
            function stateOf(event) {
                var state = eventStates.get(event);
                if (!state) throw new TypeError('Illegal invocation');
                return state;
            }
            var isTrustedGetter = Object.getOwnPropertyDescriptor({
                get isTrusted() { return stateOf(this).isTrusted; }
            }, 'isTrusted').get;
            var BaseEvent = globalThis.Event = function Event(type, init) {
                init = init || {};
                // Initialize on `this` whenever it's an object: this covers
                // both `new Event(...)` and `Event.call(subclassInstance, ...)`.
                var obj = (this && typeof this === 'object') ? this : Object.create(Event.prototype);
                eventStates.set(obj, {
                    type: type === undefined ? '' : String(type),
                    bubbles: !!init.bubbles,
                    cancelable: !!init.cancelable,
                    composed: !!init.composed,
                    defaultPrevented: false,
                    eventPhase: 0,
                    isTrusted: false,
                    timeStamp: typeof performance === 'object' ? performance.now() : 0,
                    target: null,
                    currentTarget: null,
                    path: [],
                    dispatching: false,
                    stop: false,
                    immediateStop: false,
                    inPassiveListener: false,
                    detail: null
                });
                Object.defineProperty(obj, 'isTrusted', {
                    get: isTrustedGetter, enumerable: true, configurable: false
                });
                return obj;
            };
            Object.defineProperty(BaseEvent, 'length', { value: 1 });
            __aurora.__aurora_event_state__ = function(event) {
                return (event && typeof event === 'object' && eventStates.get(event)) || null;
            };
            __aurora.__aurora_trust_event__ = function(event) {
                var state = eventStates.get(event);
                if (state) state.isTrusted = true;
                return event;
            };
            function defineEventMembers(proto, accessors, methods) {
                Object.keys(accessors).forEach(function(name) {
                    var pair = accessors[name];
                    Object.defineProperty(pair[0], 'name', { value: 'get ' + name });
                    if (pair[1]) Object.defineProperty(pair[1], 'name', { value: 'set ' + name });
                    Object.defineProperty(proto, name, {
                        get: pair[0], set: pair[1], enumerable: true, configurable: true
                    });
                });
                Object.keys(methods).forEach(function(name) {
                    Object.defineProperty(proto, name, {
                        value: methods[name], writable: true, enumerable: true, configurable: true
                    });
                });
            }
            function readonly(field) {
                return [function() { return stateOf(this)[field]; }];
            }
            function cancel(state) {
                if (state.cancelable && !state.inPassiveListener) state.defaultPrevented = true;
            }
            defineEventMembers(BaseEvent.prototype, {
                type: readonly('type'),
                target: readonly('target'),
                currentTarget: readonly('currentTarget'),
                srcElement: readonly('target'),
                eventPhase: readonly('eventPhase'),
                bubbles: readonly('bubbles'),
                cancelable: readonly('cancelable'),
                defaultPrevented: readonly('defaultPrevented'),
                composed: readonly('composed'),
                timeStamp: readonly('timeStamp'),
                cancelBubble: [
                    function() { return stateOf(this).stop; },
                    function(value) { if (value) stateOf(this).stop = true; }
                ],
                returnValue: [
                    function() { return !stateOf(this).defaultPrevented; },
                    function(value) { if (!value) cancel(stateOf(this)); }
                ]
            }, {
                composedPath: function composedPath() {
                    var state = stateOf(this);
                    return state.path.filter(function(entry) {
                        return entry.closed.every(function(root) { return state.closedRoots.indexOf(root) !== -1; });
                    }).map(function(entry) { return entry.node; });
                },
                stopPropagation: function stopPropagation() { stateOf(this).stop = true; },
                stopImmediatePropagation: function stopImmediatePropagation() {
                    var state = stateOf(this);
                    state.stop = true;
                    state.immediateStop = true;
                },
                preventDefault: function preventDefault() { cancel(stateOf(this)); },
                initEvent: function initEvent(type, bubbles, cancelable) {
                    var state = stateOf(this);
                    if (state.dispatching) return;
                    state.type = String(type);
                    state.bubbles = !!bubbles;
                    state.cancelable = !!cancelable;
                    state.stop = state.immediateStop = state.defaultPrevented = false;
                }
            });
            Object.defineProperty(BaseEvent.prototype.initEvent, 'length', { value: 1 });
            [['NONE', 0], ['CAPTURING_PHASE', 1], ['AT_TARGET', 2], ['BUBBLING_PHASE', 3]].forEach(function(entry) {
                var constant = { value: entry[1], writable: false, enumerable: true, configurable: false };
                Object.defineProperty(BaseEvent, entry[0], constant);
                Object.defineProperty(BaseEvent.prototype, entry[0], constant);
            });

            globalThis.CustomEvent = function CustomEvent(type, init) {
                BaseEvent.call(this, type, init);
                stateOf(this).detail = (init && init.detail !== undefined) ? init.detail : null;
            };
            Object.defineProperty(globalThis.CustomEvent, 'length', { value: 1 });
            Object.setPrototypeOf(globalThis.CustomEvent, BaseEvent);
            globalThis.CustomEvent.prototype = Object.create(globalThis.Event.prototype);
            globalThis.CustomEvent.prototype.constructor = globalThis.CustomEvent;
            defineEventMembers(globalThis.CustomEvent.prototype, { detail: readonly('detail') }, {
                initCustomEvent: function initCustomEvent(type, bubbles, cancelable, detail) {
                    var state = stateOf(this);
                    if (state.dispatching) return;
                    this.initEvent(type, bubbles, cancelable);
                    state.detail = detail === undefined ? null : detail;
                }
            });
            Object.defineProperty(globalThis.CustomEvent.prototype.initCustomEvent, 'length', { value: 1 });

            globalThis.MessagePort = function MessagePort() {};
            globalThis.MessagePort.prototype.postMessage = function(data) {
                var target = this.__peer__;
                if (!target || target.__closed__) return;
                queueMicrotask(function() {
                    if (target.__closed__) return;
                    var event = new MessageEvent('message', { data: data, origin: '', source: null });
                    var state = eventStates.get(event);
                    state.target = state.currentTarget = target;
                    var handler = target.onmessage;
                    if (typeof handler === 'function') {
                        try { handler.call(target, event); } catch (e) { setTimeout(function(){ throw e; }, 0); }
                    }
                    var listeners = target.__listeners || [];
                    for (var i = 0; i < listeners.length; i++) {
                        try { listeners[i].call(target, event); } catch (e) { setTimeout(function(){ throw e; }, 0); }
                    }
                });
            };
            globalThis.MessagePort.prototype.start = function() {};
            globalThis.MessagePort.prototype.close = function() {
                this.__closed__ = true;
                this.onmessage = null;
                this.__listeners = [];
                this.__peer__ = null;
            };
            globalThis.MessagePort.prototype.addEventListener = function(type, listener) {
                if (type !== 'message' || typeof listener !== 'function') return;
                if (!this.__listeners) this.__listeners = [];
                this.__listeners.push(listener);
            };
            globalThis.MessagePort.prototype.removeEventListener = function(type, listener) {
                if (type !== 'message' || !this.__listeners) return;
                this.__listeners = this.__listeners.filter(function(fn) { return fn !== listener; });
            };
            globalThis.MessagePort.prototype.constructor = globalThis.MessagePort;

            globalThis.MessageChannel = function MessageChannel() {
                var port1 = Object.create(globalThis.MessagePort.prototype);
                var port2 = Object.create(globalThis.MessagePort.prototype);
                port1.__peer__ = port2;
                port2.__peer__ = port1;
                port1.onmessage = null;
                port2.onmessage = null;
                port1.__listeners = [];
                port2.__listeners = [];
                port1.__closed__ = false;
                port2.__closed__ = false;
                this.port1 = port1;
                this.port2 = port2;
            };
            globalThis.MessageChannel.prototype.constructor = globalThis.MessageChannel;

            // Event interfaces: each one's fields, read from its init
            // dictionary when given, are accessors on its own prototype.
            // A field's default sets its type: booleans and numbers are
            // coerced, strings stringified, null-defaulted fields kept as
            // given. `computed` fields derive from the others at creation.
            function scroll(axis) {
                var value = globalThis[axis === 'x' ? 'scrollX' : 'scrollY'];
                return typeof value === 'number' ? value : 0;
            }
            function modifierState(key) {
                var state = stateOf(this);
                return (key === 'Shift' && state.shiftKey) || (key === 'Control' && state.ctrlKey)
                    || (key === 'Alt' && state.altKey) || (key === 'Meta' && state.metaKey);
            }
            var modifiers = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
            var interfaces = [
                ['UIEvent', 'Event', { view: null, detail: 0, which: 0 }],
                ['MouseEvent', 'UIEvent', {
                    screenX: 0, screenY: 0, clientX: 0, clientY: 0,
                    ctrlKey: false, shiftKey: false, altKey: false, metaKey: false,
                    button: 0, buttons: 0, relatedTarget: null, movementX: 0, movementY: 0
                }, function(s, init) {
                    s.pageX = s.clientX + scroll('x'); s.pageY = s.clientY + scroll('y');
                    s.x = s.clientX; s.y = s.clientY;
                    s.offsetX = 0; s.offsetY = 0; s.layerX = s.pageX; s.layerY = s.pageY;
                    if (init.which === undefined) s.which = s.button + 1;
                }, ['pageX', 'pageY', 'x', 'y', 'offsetX', 'offsetY', 'layerX', 'layerY'],
                { getModifierState: function getModifierState(key) { return modifierState.call(this, key); } }],
                ['PointerEvent', 'MouseEvent', {
                    pointerId: 0, width: 1, height: 1, pressure: 0, tangentialPressure: 0,
                    tiltX: 0, tiltY: 0, twist: 0, altitudeAngle: Math.PI / 2, azimuthAngle: 0,
                    pointerType: '', isPrimary: false
                }, null, [], {
                    getCoalescedEvents: function getCoalescedEvents() { return []; },
                    getPredictedEvents: function getPredictedEvents() { return []; }
                }],
                ['WheelEvent', 'MouseEvent', { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 }],
                ['DragEvent', 'MouseEvent', { dataTransfer: null }],
                ['KeyboardEvent', 'UIEvent', {
                    key: '', code: '', location: 0,
                    ctrlKey: false, shiftKey: false, altKey: false, metaKey: false,
                    repeat: false, isComposing: false, charCode: 0, keyCode: 0
                }, function(s, init) {
                    if (init.which === undefined) s.which = s.keyCode || s.charCode;
                }, [], { getModifierState: function getModifierState(key) { return modifierState.call(this, key); } }],
                ['FocusEvent', 'UIEvent', { relatedTarget: null }],
                ['InputEvent', 'UIEvent', { data: null, isComposing: false, inputType: '', dataTransfer: null },
                    null, [], { getTargetRanges: function getTargetRanges() { return []; } }],
                ['CompositionEvent', 'UIEvent', { data: '' }],
                ['TouchEvent', 'UIEvent', Object.assign({ touches: null, targetTouches: null, changedTouches: null }, modifiers)],
                ['AnimationEvent', 'Event', { animationName: '', elapsedTime: 0, pseudoElement: '' }],
                ['TransitionEvent', 'Event', { propertyName: '', elapsedTime: 0, pseudoElement: '' }],
                ['ProgressEvent', 'Event', { lengthComputable: false, loaded: 0, total: 0 }],
                ['PopStateEvent', 'Event', { state: null, hasUAVisualTransition: false }],
                ['HashChangeEvent', 'Event', { oldURL: '', newURL: '' }],
                ['BeforeUnloadEvent', 'Event', {}],
                ['PageTransitionEvent', 'Event', { persisted: false }],
                ['StorageEvent', 'Event', { key: null, oldValue: null, newValue: null, url: '', storageArea: null }],
                ['ClipboardEvent', 'Event', { clipboardData: null }],
                ['SubmitEvent', 'Event', { submitter: null }],
                ['ErrorEvent', 'Event', { message: '', filename: '', lineno: 0, colno: 0, error: null }],
                ['MessageEvent', 'Event', { data: null, origin: '', lastEventId: '', source: null, ports: null },
                    function(s) { s.ports = Object.freeze(Array.isArray(s.ports) ? s.ports.slice() : []); }],
                ['PromiseRejectionEvent', 'Event', { promise: null, reason: undefined }],
                ['MediaQueryListEvent', 'Event', { media: '', matches: false }]
            ];
            function coerce(value, fallback) {
                if (value === undefined) return fallback;
                switch (typeof fallback) {
                    case 'boolean': return !!value;
                    case 'number': return Number(value);
                    case 'string': return String(value);
                    default: return value;
                }
            }
            interfaces.forEach(function(entry) {
                var name = entry[0], Parent = globalThis[entry[1]], fields = entry[2];
                var compute = entry[3], computed = entry[4] || [], methods = entry[5] || {};
                var Interface = {
                    [name]: function(type, init) {
                        init = init || {};
                        Parent.call(this, type, init);
                        var state = stateOf(this);
                        Object.keys(fields).forEach(function(field) {
                            state[field] = coerce(init[field], fields[field]);
                        });
                        if (compute) compute(state, init);
                        return this;
                    }
                }[name];
                Object.defineProperty(Interface, 'length', { value: 1 });
                Interface.prototype = Object.create(Parent.prototype, {
                    constructor: { value: Interface, writable: true, configurable: true }
                });
                Object.setPrototypeOf(Interface, Parent);
                var accessors = {};
                Object.keys(fields).concat(computed).forEach(function(field) {
                    if (!(field in Parent.prototype)) accessors[field] = readonly(field);
                });
                defineEventMembers(Interface.prototype, accessors, methods);
                globalThis[name] = Interface;
            });
            [['DOM_DELTA_PIXEL', 0], ['DOM_DELTA_LINE', 1], ['DOM_DELTA_PAGE', 2]].forEach(function(c) {
                Object.defineProperty(globalThis.WheelEvent, c[0], { value: c[1], enumerable: true });
                Object.defineProperty(globalThis.WheelEvent.prototype, c[0], { value: c[1], enumerable: true });
            });
            [['DOM_KEY_LOCATION_STANDARD', 0], ['DOM_KEY_LOCATION_LEFT', 1], ['DOM_KEY_LOCATION_RIGHT', 2], ['DOM_KEY_LOCATION_NUMPAD', 3]].forEach(function(c) {
                Object.defineProperty(globalThis.KeyboardEvent, c[0], { value: c[1], enumerable: true });
                Object.defineProperty(globalThis.KeyboardEvent.prototype, c[0], { value: c[1], enumerable: true });
            });
        })();

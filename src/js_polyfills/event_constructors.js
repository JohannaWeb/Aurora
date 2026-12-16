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
                composedPath: function composedPath() { return stateOf(this).path.slice(); },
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

            globalThis.ErrorEvent = function ErrorEvent(type, init) {
                BaseEvent.call(this, type, init);
                init = init || {};
                this.message = init.message || ''; this.error = init.error || null;
            };
            globalThis.ErrorEvent.prototype = Object.create(globalThis.Event.prototype);

            globalThis.MessageEvent = function MessageEvent(type, init) {
                BaseEvent.call(this, type, init);
                init = init || {};
                this.data = init.data !== undefined ? init.data : null;
                this.origin = init.origin || ''; this.source = init.source || null;
            };
            globalThis.MessageEvent.prototype = Object.create(globalThis.Event.prototype);

            globalThis.MediaQueryListEvent = function MediaQueryListEvent(type, init) {
                BaseEvent.call(this, type, init);
                init = init || {};
                this.media = init.media !== undefined ? String(init.media) : '';
                this.matches = !!init.matches;
            };
            globalThis.MediaQueryListEvent.prototype = Object.create(globalThis.Event.prototype);
            globalThis.MediaQueryListEvent.prototype.constructor = globalThis.MediaQueryListEvent;

            globalThis.MessagePort = function MessagePort() {};
            globalThis.MessagePort.prototype.postMessage = function(data) {
                var target = this.__peer__;
                if (!target || target.__closed__) return;
                queueMicrotask(function() {
                    if (target.__closed__) return;
                    var event = new MessageEvent('message', { data: data, origin: '', source: null });
                    event.target = target;
                    event.currentTarget = target;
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

            globalThis.PromiseRejectionEvent = function PromiseRejectionEvent(type, init) {
                BaseEvent.call(this, type, init);
                init = init || {};
                this.promise = init.promise || null; this.reason = init.reason;
            };
            globalThis.PromiseRejectionEvent.prototype = Object.create(globalThis.Event.prototype);
        })();

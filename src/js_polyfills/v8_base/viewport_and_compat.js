    globalThis.PerformanceObserver = function PerformanceObserver(cb) { this._cb = cb; };
    PerformanceObserver.prototype.observe = function() {};
    PerformanceObserver.prototype.disconnect = function() {};
    PerformanceObserver.prototype.takeRecords = function() { return []; };
    PerformanceObserver.supportedEntryTypes = [];

    globalThis.ReportingObserver = function ReportingObserver(cb) { this._cb = cb; };
    ReportingObserver.prototype.observe = function() {};
    ReportingObserver.prototype.disconnect = function() {};
    ReportingObserver.prototype.takeRecords = function() { return []; };

    globalThis.requestIdleCallback = function(cb) {
        return setTimeout(function() {
            cb({ didTimeout: false, timeRemaining: function() { return 50; } });
        }, 1);
    };
    globalThis.cancelIdleCallback = function(id) { clearTimeout(id); };

    if (typeof WeakMap === 'function') {
        (function(NativeWeakMap) {
            var primitiveBoxes = {};
            function boxWeakKey(key) {
                if ((typeof key === 'object' && key !== null) || typeof key === 'function') {
                    return key;
                }
                var type = typeof key;
                var id = type + ':' + String(key);
                return primitiveBoxes[id] || (primitiveBoxes[id] = { value: key });
            }
            globalThis.WeakMap = function WeakMap(iterable) {
                var map = new NativeWeakMap();
                Object.defineProperty(this, '__aurora_native_weakmap__', { value: map });
                if (iterable) {
                    for (var i = 0; i < iterable.length; i++) this.set(iterable[i][0], iterable[i][1]);
                }
            };
            globalThis.WeakMap.prototype.set = function(key, value) {
                this.__aurora_native_weakmap__.set(boxWeakKey(key), value);
                return this;
            };
            globalThis.WeakMap.prototype.get = function(key) {
                return this.__aurora_native_weakmap__.get(boxWeakKey(key));
            };
            globalThis.WeakMap.prototype.has = function(key) {
                return this.__aurora_native_weakmap__.has(boxWeakKey(key));
            };
            globalThis.WeakMap.prototype.delete = function(key) {
                return this.__aurora_native_weakmap__.delete(boxWeakKey(key));
            };
        })(WeakMap);
    }

    if (!Object.prototype.some) {
        Object.defineProperty(Object.prototype, 'some', {
            value: function(callback, thisArg) {
                if (typeof callback !== 'function') return false;
                var keys = Object.keys(this);
                for (var i = 0; i < keys.length; i++) {
                    if (callback.call(thisArg, this[keys[i]], i, this)) return true;
                }
                return false;
            },
            configurable: true,
            writable: true
        });
    }

    function viewportMetric(index, fallback) {
        var v = typeof globalThis.__aurora_view__ === 'function' ? globalThis.__aurora_view__() : null;
        return v ? v[index] : fallback;
    }

    [['innerWidth', 0, 1200], ['innerHeight', 1, 800], ['outerWidth', 0, 1200], ['outerHeight', 1, 800]].forEach(function(entry) {
        Object.defineProperty(globalThis, entry[0], {
            get: function() { return viewportMetric(entry[1], entry[2]); },
            set: function(value) {
                // Replaceable: assigning shadows the accessor with the value.
                Object.defineProperty(globalThis, entry[0], {
                    value: value, writable: true, enumerable: true, configurable: true
                });
            },
            enumerable: true, configurable: true
        });
    });
    if (!('onresize' in globalThis)) globalThis.onresize = null;

    (function() {
        var tracked = [];
        function evalMedia(query) {
            var result = typeof globalThis.__aurora_match_media__ === 'function'
                ? globalThis.__aurora_match_media__(query) : null;
            return result ? [!!result[0], String(result[1])] : [false, query];
        }
        function updateTracking(mql) {
            var s = mql.__mql__;
            var changeListeners = mql.__ael && mql.__ael.change;
            var active = (changeListeners && changeListeners.length > 0)
                || s.legacy.length > 0 || typeof s.onchange === 'function';
            var idx = tracked.indexOf(mql);
            if (active && idx < 0) {
                s.lastMatches = evalMedia(s.query)[0];
                tracked.push(mql);
            } else if (!active && idx >= 0) {
                tracked.splice(idx, 1);
            }
        }
        function MediaQueryList(query) {
            var initial = evalMedia(query);
            Object.defineProperty(this, '__mql__', {
                value: { query: query, media: initial[1], lastMatches: initial[0], legacy: [], onchange: null }
            });
        }
        MediaQueryList.prototype = Object.create(globalThis.EventTarget.prototype);
        MediaQueryList.prototype.constructor = MediaQueryList;
        Object.defineProperty(MediaQueryList.prototype, 'media', {
            get: function() { return this.__mql__.media; }, enumerable: true, configurable: true
        });
        Object.defineProperty(MediaQueryList.prototype, 'matches', {
            get: function() { return evalMedia(this.__mql__.query)[0]; }, enumerable: true, configurable: true
        });
        Object.defineProperty(MediaQueryList.prototype, 'onchange', {
            get: function() { return this.__mql__.onchange; },
            set: function(fn) {
                this.__mql__.onchange = typeof fn === 'function' ? fn : null;
                updateTracking(this);
            },
            enumerable: true, configurable: true
        });
        MediaQueryList.prototype.addEventListener = function(type, listener, options) {
            globalThis.EventTarget.prototype.addEventListener.call(this, type, listener, options);
            if (type === 'change') updateTracking(this);
        };
        MediaQueryList.prototype.removeEventListener = function(type, listener, options) {
            globalThis.EventTarget.prototype.removeEventListener.call(this, type, listener, options);
            if (type === 'change') updateTracking(this);
        };
        MediaQueryList.prototype.addListener = function(fn) {
            if (typeof fn !== 'function' && (!fn || typeof fn.handleEvent !== 'function')) return;
            if (this.__mql__.legacy.indexOf(fn) < 0) this.__mql__.legacy.push(fn);
            updateTracking(this);
        };
        MediaQueryList.prototype.removeListener = function(fn) {
            var idx = this.__mql__.legacy.indexOf(fn);
            if (idx >= 0) this.__mql__.legacy.splice(idx, 1);
            updateTracking(this);
        };
        globalThis.MediaQueryList = MediaQueryList;
        globalThis.matchMedia = function(query) {
            return new MediaQueryList(String(query));
        };
        globalThis.__aurora_fire_resize_event__ = function() {
            var winEvt = new Event('resize', { bubbles: false, cancelable: false });
            winEvt.isTrusted = true;
            globalThis.dispatchEvent(winEvt);
            var vv = globalThis.visualViewport;
            if (vv) {
                var vvEvt = new Event('resize', { bubbles: false, cancelable: false });
                vvEvt.isTrusted = true;
                vv.dispatchEvent(vvEvt);
            }
            var snapshot = tracked.slice();
            for (var i = 0; i < snapshot.length; i++) {
                var mql = snapshot[i];
                var s = mql.__mql__;
                var now = evalMedia(s.query)[0];
                if (now === s.lastMatches) continue;
                s.lastMatches = now;
                var changeEvt = new MediaQueryListEvent('change', { media: s.media, matches: now });
                changeEvt.isTrusted = true;
                mql.dispatchEvent(changeEvt);
                var legacy = s.legacy.slice();
                for (var j = 0; j < legacy.length; j++) {
                    var fn = typeof legacy[j] === 'function' ? legacy[j] : legacy[j].handleEvent;
                    try { fn.call(mql, changeEvt); }
                    catch (e) { setTimeout(function() { throw e; }, 0); }
                }
            }
        };
    })();

    // VisualViewport: ytd-app.attached() does
    // `window.visualViewport.addEventListener('resize'|'scroll', ...)`; built on
    // EventTarget so resize events and live dimensions reach listeners.
    globalThis.visualViewport = (function() {
        var vv = new globalThis.EventTarget();
        [['width', 0, 1200], ['height', 1, 800], ['pageLeft', 2, 0], ['pageTop', 3, 0]].forEach(function(entry) {
            Object.defineProperty(vv, entry[0], {
                get: function() { return viewportMetric(entry[1], entry[2]); },
                enumerable: true, configurable: true
            });
        });
        vv.offsetLeft = 0; vv.offsetTop = 0;
        vv.scale = 1;
        vv.onresize = null; vv.onscroll = null;
        return vv;
    })();

    globalThis.Screen = function Screen() {
        this.colorDepth = 24; this.pixelDepth = 24;
        this.orientation = { angle: 0, type: 'landscape-primary', onchange: null };
    };
    [['width', 0, 1440], ['height', 1, 1024], ['availWidth', 0, 1440], ['availHeight', 1, 1024]].forEach(function(entry) {
        Object.defineProperty(globalThis.Screen.prototype, entry[0], {
            get: function() { return viewportMetric(entry[1], entry[2]); },
            enumerable: true, configurable: true
        });
    });
    globalThis.screen = new globalThis.Screen();

    var playerContextDefaults = {
        WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0',
            rootElementId: 'movie_player'
        },
        WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_BACKGROUND_AUDIO_PLAYER: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_BACKGROUND_AUDIO_PLAYER',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0'
        },
        WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_SFV_AUDIO_ITEM: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_SFV_AUDIO_ITEM',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0'
        },
        WEB_PLAYER_CONTEXT_CONFIG_ID_MWEB_SFV_AUDIO_ITEM: {
            contextId: 'WEB_PLAYER_CONTEXT_CONFIG_ID_MWEB_SFV_AUDIO_ITEM',
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0'
        }
    };
    globalThis.yt = globalThis.yt || {};
    globalThis.yt.config_ = globalThis.yt.config_ || {};
    globalThis.ytcfg = globalThis.ytcfg || {};
    globalThis.ytcfg.data_ = globalThis.ytcfg.data_ || {};
    function createPlayerContextConfig(id) {
        id = id && id !== 'undefined' && id !== 'null'
            ? String(id)
            : 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH';
        return {
            contextId: id,
            serializedExperimentIds: '0',
            serializedExperimentFlags: '0',
            rootElementId: id === 'WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH'
                ? 'movie_player'
                : undefined
        };
    }
    function makePlayerContextConfigs(existing) {
        var store = Object.assign({}, playerContextDefaults, existing || {});
        if (typeof Proxy !== 'function') return store;
        return new Proxy(store, {
            get: function(target, prop) {
                if (typeof prop === 'string' && !(prop in target) &&
                    (prop.indexOf('WEB_PLAYER_CONTEXT_CONFIG_ID_') === 0 ||
                     prop === 'undefined' || prop === 'null')) {
                    target[prop] = createPlayerContextConfig(prop);
                }
                return target[prop];
            }
        });
    }
    function installPlayerContextConfigProperty(target) {
        var current = makePlayerContextConfigs(target.WEB_PLAYER_CONTEXT_CONFIGS);
        try {
            Object.defineProperty(target, 'WEB_PLAYER_CONTEXT_CONFIGS', {
                get: function() { return current; },
                set: function(value) { current = makePlayerContextConfigs(value); },
                configurable: true
            });
        } catch (e) {
            target.WEB_PLAYER_CONTEXT_CONFIGS = current;
        }
    }
    installPlayerContextConfigProperty(globalThis.yt.config_);
    installPlayerContextConfigProperty(globalThis.ytcfg.data_);
    globalThis.ytcfg.get = globalThis.ytcfg.get || function(name) { return this.data_[name]; };
    function mergeYtConfig(target, values) {
        values = values || {};
        if (values.WEB_PLAYER_CONTEXT_CONFIGS) {
            values = Object.assign({}, values, {
                WEB_PLAYER_CONTEXT_CONFIGS: Object.assign(
                    {},
                    playerContextDefaults,
                    target.WEB_PLAYER_CONTEXT_CONFIGS || {},
                    values.WEB_PLAYER_CONTEXT_CONFIGS
                )
            });
        }
        Object.assign(target, values);
        target.WEB_PLAYER_CONTEXT_CONFIGS =
            Object.assign({}, playerContextDefaults, target.WEB_PLAYER_CONTEXT_CONFIGS || {});
    }
    globalThis.ytcfg.set = globalThis.ytcfg.set || function(values) {
        mergeYtConfig(this.data_, values);
        mergeYtConfig(globalThis.yt.config_, values);
    };

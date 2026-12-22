    // Media decoration — HTMLMediaElement state wired to the native player,
    // which plays a MediaSource (via blob: URL or srcObject), a URL or a Blob.
    var scheduleMediaTask = globalThis.setTimeout;
    // Each media element's members live in an engine-private table; the
    // HTMLMediaElement/HTMLVideoElement prototypes delegate to it, so the
    // elements themselves carry no own properties.
    var mediaMembers = new WeakMap();
    function mediaMember(el) {
        var members = mediaMembers.get(el);
        if (!members) throw new TypeError('Illegal invocation');
        return members;
    }
    function defineMediaMembers(proto, readonly, writable, methods) {
        if (!proto) return;
        readonly.forEach(function(name) {
            var get = Object.getOwnPropertyDescriptor({
                get [name]() { return mediaMember(this)[name]; }
            }, name).get;
            Object.defineProperty(proto, name, { get: get, enumerable: true, configurable: true });
        });
        writable.forEach(function(name) {
            var d = Object.getOwnPropertyDescriptor({
                get [name]() { return mediaMember(this)[name]; },
                set [name](v) { mediaMember(this)[name] = v; }
            }, name);
            Object.defineProperty(proto, name, { get: d.get, set: d.set, enumerable: true, configurable: true });
        });
        methods.forEach(function(name) {
            var method = ({
                [name]() { return mediaMember(this)[name].apply(this, arguments); }
            })[name];
            Object.defineProperty(proto, name, { value: method, writable: true, enumerable: true, configurable: true });
        });
    }
    if (globalThis.HTMLMediaElement) {
        defineMediaMembers(HTMLMediaElement.prototype, [
            'error', 'currentSrc', 'networkState', 'buffered', 'readyState', 'seeking',
            'duration', 'paused', 'played', 'seekable', 'ended', 'textTracks'
        ], [
            'src', 'srcObject', 'crossOrigin', 'preload', 'currentTime', 'defaultPlaybackRate',
            'playbackRate', 'autoplay', 'loop', 'controls', 'volume', 'muted', 'defaultMuted'
        ], ['load', 'canPlayType', 'play', 'pause', 'addTextTrack', 'captureStream']);
        [['NETWORK_EMPTY', 0], ['NETWORK_IDLE', 1], ['NETWORK_LOADING', 2], ['NETWORK_NO_SOURCE', 3],
         ['HAVE_NOTHING', 0], ['HAVE_METADATA', 1], ['HAVE_CURRENT_DATA', 2],
         ['HAVE_FUTURE_DATA', 3], ['HAVE_ENOUGH_DATA', 4]].forEach(function(c) {
            var d = { value: c[1], writable: false, enumerable: true, configurable: false };
            Object.defineProperty(HTMLMediaElement, c[0], d);
            Object.defineProperty(HTMLMediaElement.prototype, c[0], d);
        });
    }
    if (globalThis.HTMLVideoElement) {
        defineMediaMembers(HTMLVideoElement.prototype, ['videoWidth', 'videoHeight'], [],
            ['getVideoPlaybackQuality']);
    }
    // Engine hooks: the media clock, MSE and SourceBuffer reach an element's
    // state through these, never through the element.
    __aurora.__aurora_media_sync__ = function(el, info) {
        var members = mediaMembers.get(el);
        if (members) members.__sync__(info);
    };
    __aurora.__aurora_mse_update__ = function(el, info) {
        var members = mediaMembers.get(el);
        if (members) members.__mse_update__(info);
    };
    __aurora.__aurora_mse_error__ = function(el, kind) {
        var members = mediaMembers.get(el);
        if (members) members.__mse_error__(kind);
    };
    __aurora.__aurora_media_set_size__ = function(el, width, height) {
        var members = mediaMembers.get(el);
        if (members) members.__set_size__(width, height);
    };
    __aurora.__aurora_media_tracks__ = function(el) {
        var members = mediaMembers.get(el);
        return members ? members.__tracks__ : null;
    };
    __aurora.__aurora_is_media_element__ = function(el) { return mediaMembers.has(el); };
    __aurora.__aurora_install_media_element__ = function(el) {
        if (!el || mediaMembers.has(el)) return;
        var m = Object.create(null);
        mediaMembers.set(el, m);
        var fire = function(type) {
            var ev = new Event(type);
            if (typeof el.dispatchEvent === 'function') {
                try { el.dispatchEvent(ev); } catch (e) {}
            } else {
                var handler = el['on' + type];
                if (typeof handler === 'function') {
                    try { handler.call(el, ev); } catch (e) {}
                }
            }
        };
        var state = {
            currentTime: 0, duration: NaN, paused: true, ended: false,
            seeking: false, readyState: 0, networkState: 0,
            volume: 1, muted: el.hasAttribute('muted'),
            playbackRate: 1, defaultPlaybackRate: 1,
            crossOrigin: null, src: el.getAttribute('src') || '', currentSrc: '',
            error: null, srcObject: null,
            videoWidth: 0,
            videoHeight: 0,
            textTracks: []
        };
        m.__set_size__ = function(width, height) {
            state.videoWidth = width;
            state.videoHeight = height;
        };
        var attachedMediaSource = null;
        var usesPlayer = false;
        var loadedDataFired = false;
        // A URL whose loading waits for play() (preload="none").
        var deferredLoad = null;
        var autoplaying = true;

        function queueMediaEvent(type) {
            var gen = attachGen;
            scheduleMediaTask(function() {
                if (gen === attachGen) fire(type);
            }, 0);
        }

        var attachGen = 0;
        var pendingPlayResolvers = [];

        function resolvePendingPlays() {
            pendingPlayResolvers.splice(0).forEach(function(play) { play.resolve(); });
        }

        function failLoad() {
            state.error = new globalThis.MediaError(state.readyState === 0 ? 4 : 2, 'The media could not be loaded');
            state.networkState = state.readyState === 0 ? 3 : 1;
            pendingPlayResolvers.splice(0).forEach(function(play) {
                play.reject(new DOMException('The element has no supported sources.', 'NotSupportedError'));
            });
            queueMediaEvent('error');
        }

        function detachMediaSource() {
            attachGen++;
            if (attachedMediaSource) {
                var prev = attachedMediaSource;
                attachedMediaSource = null;
                try { __aurora.__aurora_mse__.detach(prev); } catch (e) {}
                state.videoWidth = 0;
                state.videoHeight = 0;
            }
            if (usesPlayer) mediaControl('detach', 0);
            usesPlayer = false;
            loadedDataFired = false;
            deferredLoad = null;
            state.ended = false;
            state.seeking = false;
            resolvePendingPlays();
        }

        // https://html.spec.whatwg.org/multipage/media.html#concept-media-load-algorithm
        function selectResource() {
            detachMediaSource();
            autoplaying = true;
            state.readyState = 0;
            state.networkState = 0;
            state.currentTime = 0;
            state.duration = NaN;
            state.error = null;
            state.currentSrc = '';
            var object = state.srcObject || (state.src && __aurora.__aurora_resolve_object_url__(state.src));
            if (object instanceof MediaSource) {
                state.currentSrc = state.srcObject ? '' : state.src;
                attachMediaSource(object);
                return;
            }
            var load = function() {
                usesPlayer = true;
                state.networkState = 2;
                mediaControl('muted', state.muted);
                return __aurora.__aurora_media_load__(
                    el, state.src || null,
                    object ? object._bytes : undefined, !state.paused);
            };
            if (m.preload === 'none' && !m.autoplay && state.paused) {
                if (!state.src && !el.querySelector('source')) return;
                deferredLoad = load;
                state.networkState = 1;
                return;
            }
            var chosen = load();
            if (chosen === null) {
                usesPlayer = false;
                state.networkState = 0;
                return;
            }
            state.currentSrc = chosen;
            state.videoWidth = 0;
            state.videoHeight = 0;
            fire('loadstart');
        }

        function attachMediaSource(ms) {
            detachMediaSource();
            usesPlayer = true;
            mediaControl('attach', !state.paused);
            state.currentTime = 0;
            state.videoWidth = 0;
            state.videoHeight = 0;
            state.readyState = 0;
            state.networkState = 2;
            state.duration = NaN;
            state.error = null;
            fire('loadstart');
            var myGen = attachGen;
            scheduleMediaTask(function() {
                if (myGen !== attachGen) return;
                attachedMediaSource = ms;
                var ok = __aurora.__aurora_mse__.attach(ms, el);
                if (!ok) {
                    attachedMediaSource = null;
                    state.error = new globalThis.MediaError(4, 'MediaSource is already attached to another media element');
                    state.networkState = 3;
                    fire('error');
                }
            }, 0);
        }

        function mediaControl(cmd, arg) {
            if (typeof __aurora.__aurora_media_control__ === 'function') {
                __aurora.__aurora_media_control__(el, cmd, arg);
            }
        }

        Object.defineProperty(m, '__sync__', {
            value: function(info) {
                if (!info) return;
                if (!state.seeking && typeof info.currentTime === 'number' && isFinite(info.currentTime)) {
                    state.currentTime = info.currentTime;
                }
                if (info.currentSrc) state.currentSrc = info.currentSrc;
                if (info.duration !== undefined) {
                    state.duration = info.duration;
                    state.networkState = 1;
                    queueMediaEvent('durationchange');
                }
                if (info.loadFailed) failLoad();
                if (info.seeked && state.seeking) finishSeek();
                if (info.readyState !== undefined) setReadyState(info.readyState);
                if (info.dimensionsChanged && info.videoWidth > 0 && info.videoHeight > 0) {
                    state.videoWidth = info.videoWidth;
                    state.videoHeight = info.videoHeight;
                    fire('resize');
                }
                if (info.timeupdate) {
                    fire('timeupdate');
                }
                if (info.ended && m.loop) {
                    performSeek(0);
                    if (!state.paused) mediaControl('play', 0);
                } else if (info.ended && !state.ended && !state.seeking) {
                    state.ended = true;
                    state.paused = true;
                    fire('ended');
                }
            },
            configurable: true
        });

        m.__tracks__ = __aurora.__aurora_new_media_tracks__();

        // https://html.spec.whatwg.org/multipage/media.html#ready-states
        function setReadyState(next) {
            var prev = state.readyState;
            state.readyState = next;
            if (prev < 1 && next >= 1) queueMediaEvent('loadedmetadata');
            if (prev >= 3 && next < 3 && !state.paused && !state.ended) queueMediaEvent('waiting');
            if (next >= 2 && !loadedDataFired) {
                loadedDataFired = true;
                queueMediaEvent('loadeddata');
            }
            if (prev < 3 && next >= 3) {
                queueMediaEvent('canplay');
                if (!state.paused) {
                    queueMediaEvent('playing');
                    queueMediaTask(resolvePendingPlays);
                } else if (autoplaying && m.autoplay && state.muted) {
                    // Like other browsers, do not start sound unasked.
                    el.play();
                }
            }
            if (prev < 4 && next === 4) queueMediaEvent('canplaythrough');
        }

        function finishSeek() {
            state.seeking = false;
            queueMediaEvent('timeupdate');
            queueMediaEvent('seeked');
            if ((!attachedMediaSource || attachedMediaSource.readyState === 'ended')
                && state.currentTime >= state.duration - 1e-4 && !state.ended) {
                state.ended = true;
                state.paused = true;
                queueMediaEvent('ended');
            }
        }

        function performSeek(target) {
            var t = Number(target);
            if (isNaN(t)) return;
            if (t < 0) t = 0;
            if (isFinite(state.duration) && state.duration >= 0 && t > state.duration) {
                t = state.duration;
            }
            if (!isFinite(t)) return;
            state.currentTime = t;
            state.ended = false;
            if (!usesPlayer) return;
            state.seeking = true;
            mediaControl('seek', t);
            queueMediaEvent('seeking');
            // The media clock reports when the target has been decoded.
            setReadyState(Math.min(state.readyState, 1));
        }

        function queueMediaTask(fn) {
            scheduleMediaTask(fn, 0);
        }

        Object.defineProperty(m, '__mse_update__', {
            value: function(info) {
                if (!attachedMediaSource || !info) return;
                if (typeof info.duration === 'number' && !isNaN(info.duration) && info.duration !== state.duration) {
                    state.duration = info.duration;
                    queueMediaEvent('durationchange');
                }
                if (info.hasInit) setReadyState(Math.max(state.readyState, 1));
                if (info.ended) {
                    state.networkState = 1;
                }
            },
            configurable: true
        });

        Object.defineProperty(m, '__mse_error__', {
            value: function(kind) {
                if (state.readyState === 0) {
                    state.error = new globalThis.MediaError(4, 'MSE ' + kind + ' error before HAVE_METADATA');
                    state.networkState = 3;
                    scheduleMediaTask(function() { fire('error'); }, 0);
                    if (attachedMediaSource) {
                        var ms = attachedMediaSource;
                        attachedMediaSource = null;
                        __aurora.__aurora_mse__.detach(ms);
                    }
                } else {
                    var code = (kind === 'network') ? 2 : 3;
                    state.error = new globalThis.MediaError(code, 'MSE ' + kind + ' error');
                    state.networkState = 1;
                    queueMediaEvent('error');
                }
            },
            configurable: true
        });

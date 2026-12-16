    // Media decoration — HTMLMediaElement state wired to MediaSource
    // Extensions (via blob: URL or srcObject) and plain URL fallback.
    if (typeof __aurora.__aurora_TimeRanges__ !== 'function') {
        __aurora.__aurora_TimeRanges__ = globalThis.TimeRanges;
    }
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
            'duration', 'paused', 'played', 'seekable', 'ended', 'audioTracks',
            'videoTracks', 'textTracks'
        ], [
            'src', 'srcObject', 'crossOrigin', 'preload', 'currentTime', 'defaultPlaybackRate',
            'playbackRate', 'autoplay', 'loop', 'controls', 'volume', 'muted', 'defaultMuted'
        ], ['load', 'canPlayType', 'fastSeek', 'play', 'pause', 'addTextTrack', 'captureStream']);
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
            volume: 1, muted: false, defaultMuted: false,
            playbackRate: 1, defaultPlaybackRate: 1,
            autoplay: false, loop: false, controls: false, preload: 'metadata',
            crossOrigin: null, currentSrc: el.getAttribute('src') || '',
            error: null, srcObject: null,
            videoWidth: el.localName === 'video' ? 640 : 0,
            videoHeight: el.localName === 'video' ? 360 : 0,
            textTracks: []
        };
        m.__set_size__ = function(width, height) {
            state.videoWidth = width;
            state.videoHeight = height;
        };
        var attachedMediaSource = null;
        var metadataFired = false;
        var loadedDataFired = false;
        var canPlayFired = false;
        var canPlayThroughFired = false;

        function queueMediaEvent(type) {
            var source = attachedMediaSource;
            scheduleMediaTask(function() {
                if (attachedMediaSource === source) fire(type);
            }, 0);
        }

        var attachGen = 0;
        var pendingPlayResolvers = [];

        function resolvePendingPlays() {
            if (!pendingPlayResolvers.length) return;
            var list = pendingPlayResolvers.slice();
            pendingPlayResolvers.length = 0;
            for (var i = 0; i < list.length; i++) {
                try { list[i](); } catch (e) {}
            }
        }

        function detachMediaSource() {
            attachGen++;
            if (attachedMediaSource) {
                var prev = attachedMediaSource;
                attachedMediaSource = null;
                try { prev._detach(); } catch (e) {}
                state.videoWidth = 0;
                state.videoHeight = 0;
            }
            metadataFired = false;
            loadedDataFired = false;
            canPlayFired = false;
            canPlayThroughFired = false;
            state.ended = false;
            state.seeking = false;
            resolvePendingPlays();
        }

        function attachMediaSource(ms) {
            detachMediaSource();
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
                var ok = ms._attachToElement(el);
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
                if (info.dimensionsChanged && info.videoWidth > 0 && info.videoHeight > 0) {
                    state.videoWidth = info.videoWidth;
                    state.videoHeight = info.videoHeight;
                    fire('resize');
                }
                if (info.timeupdate) {
                    fire('timeupdate');
                }
                if (info.waiting && !state.ended && !state.paused) {
                    if (state.readyState > 2) state.readyState = 2;
                    canPlayFired = false;
                    fire('waiting');
                }
                if (info.resumed && !state.ended && !state.paused) {
                    if (state.readyState < 3) state.readyState = 3;
                    canPlayFired = true;
                    fire('canplay');
                    fire('playing');
                }
                if (info.ended && !state.ended) {
                    state.ended = true;
                    state.paused = true;
                    fire('ended');
                }
            },
            configurable: true
        });

        var seekGen = 0;
        var audioTracks = typeof globalThis.AudioTrackList === 'function' ? new globalThis.AudioTrackList() : [];
        var videoTracks = typeof globalThis.VideoTrackList === 'function' ? new globalThis.VideoTrackList() : [];
        Object.defineProperty(m, 'audioTracks', {
            get: function() { return audioTracks; },
            enumerable: true,
            configurable: true
        });
        Object.defineProperty(m, 'videoTracks', {
            get: function() { return videoTracks; },
            enumerable: true,
            configurable: true
        });

        function isTimeBuffered(t) {
            if (!attachedMediaSource) return true;
            var buf = attachedMediaSource._computeBuffered();
            var isEnded = attachedMediaSource.readyState === 'ended';
            if (t <= 0.001 && buf.length > 0 && buf.start(0) < 0.25 && buf.end(0) > buf.start(0)) {
                return true;
            }
            for (var i = 0; i < buf.length; i++) {
                var start = buf.start(i);
                var end = buf.end(i);
                if (isEnded) {
                    if (t >= start - 0.05 && t <= end + 0.05) return true;
                } else {
                    if (t >= start - 0.05 && t < end - 1e-4) return true;
                }
            }
            if (isEnded && buf.length > 0) {
                var lastEnd = buf.end(buf.length - 1);
                if (t >= lastEnd - 0.05) return true;
            }
            return false;
        }

        function completeSeekIfReady(gen, fromEndOfStream) {
            if (!state.seeking || gen !== seekGen) return;
            if (!fromEndOfStream && !isTimeBuffered(state.currentTime)) return;
            var myGen = gen;
            queueMediaTask(function() {
                if (!state.seeking || myGen !== seekGen) return;
                if (isFinite(state.duration) && state.currentTime > state.duration) {
                    state.currentTime = state.duration;
                }
                mediaControl('seek', state.currentTime);
                state.seeking = false;
                var targetReady = (attachedMediaSource && attachedMediaSource.readyState === 'ended') ? 4 : 3;
                if (state.readyState < targetReady) state.readyState = targetReady;
                fire('timeupdate');
                fire('seeked');
                if (attachedMediaSource && attachedMediaSource.readyState === 'ended'
                    && isFinite(state.duration) && state.currentTime >= state.duration - 1e-4
                    && !state.ended) {
                    state.ended = true;
                    state.paused = true;
                    fire('ended');
                } else if (!state.paused) {
                    resolvePendingPlays();
                }
            });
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
            state.seeking = true;
            seekGen++;
            var gen = seekGen;
            mediaControl('seek', t);
            var bufferedNow = isTimeBuffered(t);
            if (attachedMediaSource && !bufferedNow && state.readyState > 1) {
                state.readyState = 1;
                canPlayFired = false;
            }
            queueMediaEvent('seeking');
            if (attachedMediaSource && !bufferedNow && !state.paused) {
                queueMediaEvent('waiting');
            }
            if (bufferedNow) {
                completeSeekIfReady(gen, false);
            }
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
                if (info.hasInit && !metadataFired) {
                    metadataFired = true;
                    if (state.readyState < 1) state.readyState = 1;
                    queueMediaEvent('loadedmetadata');
                }
                var bufferedAtPos = isTimeBuffered(state.currentTime);
                if (metadataFired && !info.ended && !state.seeking && !bufferedAtPos && state.readyState > 1) {
                    state.readyState = 1;
                    canPlayFired = false;
                    if (!state.paused) {
                        queueMediaEvent('waiting');
                    }
                }
                var seekReady = state.seeking && (bufferedAtPos || info.ended);
                if (seekReady) {
                    completeSeekIfReady(seekGen, !!info.ended);
                }
                if (info.hasBuffered && (bufferedAtPos || info.ended)) {
                    if (!state.seeking || seekReady) {
                        var targetReady = info.ended ? 4 : 3;
                        if (state.readyState < targetReady) state.readyState = targetReady;
                        if (!loadedDataFired) {
                            loadedDataFired = true;
                            queueMediaEvent('loadeddata');
                        }
                        if (!canPlayFired) {
                            canPlayFired = true;
                            queueMediaEvent('canplay');
                            if (!state.paused) {
                                queueMediaEvent('playing');
                                queueMediaTask(resolvePendingPlays);
                            } else if (state.autoplay) {
                                el.play();
                            }
                        }
                        if (info.ended && !canPlayThroughFired) {
                            canPlayThroughFired = true;
                            queueMediaEvent('canplaythrough');
                        }
                    }
                }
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
                        ms._detach();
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

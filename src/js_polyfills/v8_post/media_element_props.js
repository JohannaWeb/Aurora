        [
            'duration','paused','ended','seeking','readyState',
            'networkState','defaultMuted',
            'defaultPlaybackRate','autoplay','loop','controls','preload',
            'crossOrigin','currentSrc','error','videoWidth',
            'videoHeight','textTracks'
        ].forEach(function(key) {
            Object.defineProperty(el, key, {
                get: function() { return state[key]; },
                set: function(v) { state[key] = v; },
                configurable: true,
                enumerable: true
            });
        });
        Object.defineProperty(el, 'currentTime', {
            get: function() { return state.currentTime; },
            set: function(v) {
                performSeek(v);
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'playbackRate', {
            get: function() { return state.playbackRate; },
            set: function(v) {
                var r = Number(v);
                if (!isFinite(r) || r <= 0) return;
                state.playbackRate = r;
                mediaControl('rate', r);
                fire('ratechange');
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'volume', {
            get: function() { return state.volume; },
            set: function(v) {
                var n = Number(v);
                if (!isFinite(n) || n < 0 || n > 1) return;
                state.volume = n;
                mediaControl('volume', n);
                fire('volumechange');
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'muted', {
            get: function() { return state.muted; },
            set: function(v) {
                var b = Boolean(v);
                if (b === state.muted) return;
                state.muted = b;
                mediaControl('muted', b);
                fire('volumechange');
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'srcObject', {
            get: function() { return state.srcObject; },
            set: function(v) {
                state.srcObject = v || null;
                if (v && typeof MediaSource === 'function' && v instanceof MediaSource) {
                    state.currentSrc = '';
                    attachMediaSource(v);
                } else {
                    detachMediaSource();
                    state.readyState = 0;
                    state.networkState = 0;
                }
            },
            configurable: true,
            enumerable: true
        });
        el.HAVE_NOTHING = 0; el.HAVE_METADATA = 1; el.HAVE_CURRENT_DATA = 2;
        el.HAVE_FUTURE_DATA = 3; el.HAVE_ENOUGH_DATA = 4;
        el.NETWORK_EMPTY = 0; el.NETWORK_IDLE = 1; el.NETWORK_LOADING = 2; el.NETWORK_NO_SOURCE = 3;
        Object.defineProperty(el, 'buffered', {
            get: function() {
                if (attachedMediaSource) return attachedMediaSource._computeBuffered();
                return new TimeRanges([]);
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'played', {
            get: function() { return new TimeRanges(state.currentTime > 0 ? [[0, state.currentTime]] : []); },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(el, 'seekable', {
            get: function() {
                if (attachedMediaSource) {
                    var duration = attachedMediaSource.duration;
                    if (isNaN(duration)) return new TimeRanges([]);
                    if (isFinite(duration)) return new TimeRanges([[0, duration]]);
                    var buffered = attachedMediaSource._computeBuffered();
                    var live = attachedMediaSource._liveSeekableRange;
                    if (!buffered.length) return new TimeRanges(live ? [live] : []);
                    var end = buffered.end(buffered.length - 1);
                    return new TimeRanges([live
                        ? [Math.min(live[0], buffered.start(0)), Math.max(live[1], end)]
                        : [0, end]]);
                }
                return new TimeRanges(isFinite(state.duration) && state.duration > 0 ? [[0, state.duration]] : []);
            },
            configurable: true,
            enumerable: true
        });

        var origSetAttr = el.setAttribute;
        var origRemoveAttr = el.removeAttribute;
        function applySrc(raw) {
            var nextSrc = String(raw || '');
            detachMediaSource();
            state.srcObject = null;
            state.currentSrc = nextSrc;
            if (!nextSrc) {
                state.readyState = 0;
                state.networkState = 0;
                state.duration = NaN;
                return;
            }
            var resolved = typeof globalThis.__aurora_resolve_object_url__ === 'function'
                ? globalThis.__aurora_resolve_object_url__(nextSrc)
                : null;
            if (resolved && typeof MediaSource === 'function' && resolved instanceof MediaSource) {
                attachMediaSource(resolved);
                return;
            }
            if (/^blob:/i.test(state.currentSrc) && !resolved) {
                state.readyState = 0;
                state.networkState = 2;
                state.error = null;
                fire('loadstart');
                var errSrc = state.currentSrc;
                scheduleMediaTask(function() {
                    if (state.currentSrc !== errSrc || attachedMediaSource) return;
                    state.error = new globalThis.MediaError(4, 'Failed to resolve blob URL');
                    state.networkState = 3;
                    fire('error');
                }, 0);
                return;
            }
            state.networkState = 2;
            fire('loadstart');
            queueMicrotask(function() {
                if (state.currentSrc !== nextSrc || attachedMediaSource) return;
                state.readyState = 4;
                state.networkState = 1;
                if (isNaN(state.duration)) state.duration = 0;
                fire('loadedmetadata'); fire('loadeddata'); fire('canplay'); fire('canplaythrough');
                if (state.autoplay) el.play();
            });
        }
        if (typeof origSetAttr === 'function') {
            el.setAttribute = function(name, value) {
                origSetAttr.call(this, name, value);
                if (String(name).toLowerCase() === 'src') applySrc(value);
            };
        }
        if (typeof origRemoveAttr === 'function') {
            el.removeAttribute = function(name) {
                origRemoveAttr.call(this, name);
                if (String(name).toLowerCase() === 'src') {
                    state.currentSrc = '';
                }
            };
        }
        Object.defineProperty(el, 'src', {
            get: function() { return state.currentSrc; },
            set: function(v) {
                var s = String(v || '');
                if (typeof origSetAttr === 'function') {
                    try { origSetAttr.call(el, 'src', s); } catch (e) {}
                }
                applySrc(s);
            },
            configurable: true,
            enumerable: true
        });
        el.load = function() {
            detachMediaSource();
            state.readyState = 0;
            state.duration = NaN;
            state.currentTime = 0;
            var resolved = state.currentSrc && typeof globalThis.__aurora_resolve_object_url__ === 'function'
                ? globalThis.__aurora_resolve_object_url__(state.currentSrc)
                : null;
            if (resolved && typeof MediaSource === 'function' && resolved instanceof MediaSource) {
                attachMediaSource(resolved);
                return;
            }
            if (/^blob:/i.test(state.currentSrc) && !resolved) {
                state.readyState = 0;
                state.networkState = 2;
                state.error = null;
                fire('loadstart');
                var errSrc = state.currentSrc;
                scheduleMediaTask(function() {
                    if (state.currentSrc !== errSrc || attachedMediaSource) return;
                    state.error = new globalThis.MediaError(4, 'Failed to resolve blob URL');
                    state.networkState = 3;
                    fire('error');
                }, 0);
                return;
            }
            state.networkState = state.currentSrc ? 2 : 0;
            fire('emptied');
            if (state.currentSrc) fire('loadstart');
        };
        el.canPlayType = function(type) {
            if (typeof type !== 'string') return '';
            var t = type.trim();
            if (!t) return '';
            if (typeof globalThis.__aurora_mse_is_type_supported__ === 'function') {
                if (globalThis.__aurora_mse_is_type_supported__(t)) return 'probably';
            }
            if (/;\s*codecs\s*=/i.test(t)) return '';
            return /^(video|audio)\/(mp4|webm|ogg)\b/i.test(t) ? 'maybe' : '';
        };
        el.getVideoPlaybackQuality = function() {
            var q = typeof globalThis.__aurora_media_quality__ === 'function'
                ? globalThis.__aurora_media_quality__(el)
                : null;
            return {
                creationTime: typeof performance !== 'undefined' && performance.now ? performance.now() : 0,
                totalVideoFrames: q ? q.totalVideoFrames : 0,
                droppedVideoFrames: q ? q.droppedVideoFrames : 0,
                corruptedVideoFrames: q ? q.corruptedVideoFrames : 0
            };
        };
        el.play = function() {
            if (state.ended) {
                performSeek(0);
            }
            state.paused = false;
            state.ended = false;
            mediaControl('play', 0);
            if (!attachedMediaSource) state.readyState = Math.max(state.readyState, 4);
            queueMediaEvent('play');
            if (attachedMediaSource && (state.readyState < 3 || (state.seeking && !isTimeBuffered(state.currentTime)))) {
                if (state.readyState >= 1) {
                    queueMediaEvent('waiting');
                }
                return new Promise(function(resolve) {
                    pendingPlayResolvers.push(resolve);
                });
            }
            if (state.readyState >= 3) queueMediaEvent('playing');
            return Promise.resolve();
        };
        el.pause = function() {
            if (state.paused) return;
            state.paused = true;
            mediaControl('pause', 0);
            fire('pause');
        };
        el.fastSeek = function(t) { el.currentTime = Number(t) || 0; };
        el.addTextTrack = function(kind, label, lang) {
            var track = {
                kind: kind || 'subtitles', label: label || '', language: lang || '',
                mode: 'disabled', cues: [], activeCues: [],
                addEventListener: function(){}, removeEventListener: function(){},
                addCue: function(){}, removeCue: function(){}
            };
            state.textTracks.push(track);
            return track;
        };
        el.captureStream = function() {
            return { getTracks: function(){ return []; }, getAudioTracks: function(){ return []; },
                getVideoTracks: function(){ return []; }, addTrack: function(){}, removeTrack: function(){} };
        };
        if (state.currentSrc) applySrc(state.currentSrc);
    };

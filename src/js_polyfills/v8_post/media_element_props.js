        [
            'duration','paused','ended','seeking','readyState',
            'networkState','defaultMuted',
            'defaultPlaybackRate','autoplay','loop','controls','preload',
            'crossOrigin','currentSrc','error','videoWidth',
            'videoHeight','textTracks'
        ].forEach(function(key) {
            Object.defineProperty(m, key, {
                get: function() { return state[key]; },
                set: function(v) { state[key] = v; },
                configurable: true,
                enumerable: true
            });
        });
        Object.defineProperty(m, 'currentTime', {
            get: function() { return state.currentTime; },
            set: function(v) {
                performSeek(v);
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(m, 'playbackRate', {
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
        Object.defineProperty(m, 'volume', {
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
        Object.defineProperty(m, 'muted', {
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
        Object.defineProperty(m, 'srcObject', {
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
        Object.defineProperty(m, 'buffered', {
            get: function() {
                if (attachedMediaSource) return __aurora.__aurora_mse__.buffered(attachedMediaSource);
                return __aurora.__aurora_mse__.timeRanges([]);
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(m, 'played', {
            get: function() { return __aurora.__aurora_mse__.timeRanges(state.currentTime > 0 ? [[0, state.currentTime]] : []); },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(m, 'seekable', {
            get: function() {
                if (attachedMediaSource) {
                    var duration = attachedMediaSource.duration;
                    if (isNaN(duration)) return __aurora.__aurora_mse__.timeRanges([]);
                    if (isFinite(duration)) return __aurora.__aurora_mse__.timeRanges([[0, duration]]);
                    var buffered = __aurora.__aurora_mse__.buffered(attachedMediaSource);
                    var live = __aurora.__aurora_mse__.liveSeekableRange(attachedMediaSource);
                    if (!buffered.length) return __aurora.__aurora_mse__.timeRanges(live ? [live] : []);
                    var end = buffered.end(buffered.length - 1);
                    return __aurora.__aurora_mse__.timeRanges([live
                        ? [Math.min(live[0], buffered.start(0)), Math.max(live[1], end)]
                        : [0, end]]);
                }
                return __aurora.__aurora_mse__.timeRanges(isFinite(state.duration) && state.duration > 0 ? [[0, state.duration]] : []);
            },
            configurable: true,
            enumerable: true
        });

        var origSetAttr = Element.prototype.setAttribute;
        var origGetAttr = Element.prototype.getAttribute;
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
            var resolved = typeof __aurora.__aurora_resolve_object_url__ === 'function'
                ? __aurora.__aurora_resolve_object_url__(nextSrc)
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
        // A `src` attribute set or removed by markup or setAttribute (not
        // through the `src` setter, which applies it at once) reloads too.
        if (typeof MutationObserver === 'function') {
            new MutationObserver(function() {
                var value = origGetAttr.call(el, 'src');
                if (value === null) {
                    state.currentSrc = '';
                } else if (value !== state.currentSrc) {
                    applySrc(value);
                }
            }).observe(el, { attributes: true, attributeFilter: ['src'] });
        }
        Object.defineProperty(m, 'src', {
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
        m.load = function() {
            detachMediaSource();
            state.readyState = 0;
            state.duration = NaN;
            state.currentTime = 0;
            var resolved = state.currentSrc && typeof __aurora.__aurora_resolve_object_url__ === 'function'
                ? __aurora.__aurora_resolve_object_url__(state.currentSrc)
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
        m.canPlayType = function(type) {
            if (typeof type !== 'string') return '';
            var t = type.trim();
            if (!t) return '';
            if (typeof __aurora.__aurora_mse_is_type_supported__ === 'function') {
                if (__aurora.__aurora_mse_is_type_supported__(t)) return 'probably';
            }
            if (/;\s*codecs\s*=/i.test(t)) return '';
            return /^(video|audio)\/(mp4|webm|ogg)\b/i.test(t) ? 'maybe' : '';
        };
        m.getVideoPlaybackQuality = function() {
            var q = typeof __aurora.__aurora_media_quality__ === 'function'
                ? __aurora.__aurora_media_quality__(el)
                : null;
            return {
                creationTime: typeof performance !== 'undefined' && performance.now ? performance.now() : 0,
                totalVideoFrames: q ? q.totalVideoFrames : 0,
                droppedVideoFrames: q ? q.droppedVideoFrames : 0,
                corruptedVideoFrames: q ? q.corruptedVideoFrames : 0
            };
        };
        m.play = function() {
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
        m.pause = function() {
            if (state.paused) return;
            state.paused = true;
            mediaControl('pause', 0);
            fire('pause');
        };
        m.addTextTrack = function(kind, label, lang) {
            var track = {
                kind: kind || 'subtitles', label: label || '', language: lang || '',
                mode: 'disabled', cues: [], activeCues: [],
                addEventListener: function(){}, removeEventListener: function(){},
                addCue: function(){}, removeCue: function(){}
            };
            state.textTracks.push(track);
            return track;
        };
        m.captureStream = function() {
            return { getTracks: function(){ return []; }, getAudioTracks: function(){ return []; },
                getVideoTracks: function(){ return []; }, addTrack: function(){}, removeTrack: function(){} };
        };
        if (state.currentSrc) applySrc(state.currentSrc);
    };

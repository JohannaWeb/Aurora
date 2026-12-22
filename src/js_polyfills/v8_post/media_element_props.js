        [
            'duration','paused','ended','seeking','readyState',
            'networkState','defaultPlaybackRate',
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
        [['autoplay', 'autoplay'], ['loop', 'loop'], ['controls', 'controls'], ['defaultMuted', 'muted']].forEach(function(pair) {
            Object.defineProperty(m, pair[0], {
                get: function() { return el.hasAttribute(pair[1]); },
                set: function(v) { el.toggleAttribute(pair[1], Boolean(v)); }
            });
        });
        Object.defineProperty(m, 'preload', {
            get: function() {
                var value = (el.getAttribute('preload') || '').toLowerCase();
                if (value === '' && el.hasAttribute('preload')) return 'auto';
                return value === 'none' || value === 'auto' ? value : 'metadata';
            },
            set: function(v) { el.setAttribute('preload', String(v)); }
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
                selectResource();
            },
            configurable: true,
            enumerable: true
        });
        Object.defineProperty(m, 'buffered', {
            get: function() {
                if (attachedMediaSource) return __aurora.__aurora_mse__.buffered(attachedMediaSource);
                return __aurora.__aurora_mse__.timeRanges(usesPlayer ? __aurora.__aurora_media_buffered__(el) : []);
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

        function applySrc(raw) {
            state.src = String(raw || '');
            state.srcObject = null;
            selectResource();
        }
        // A `src` attribute set or removed by markup or setAttribute (not
        // through the `src` setter, which applies it at once) reloads too, and
        // so does the first `<source>` child.
        new MutationObserver(function() {
            var value = el.getAttribute('src') || '';
            if (value !== state.src) applySrc(value);
            else if (!state.src && !state.srcObject && state.networkState === 0) selectResource();
        }).observe(el, { attributes: true, attributeFilter: ['src'], childList: true });
        Object.defineProperty(m, 'src', {
            get: function() { return state.src; },
            set: function(v) {
                el.setAttribute('src', String(v || ''));
                applySrc(v);
            },
            configurable: true,
            enumerable: true
        });
        m.load = function() {
            fire('emptied');
            selectResource();
        };
        m.canPlayType = function(type) { return __aurora.__aurora_can_play_type__(String(type)); };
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
            autoplaying = false;
            if (deferredLoad) {
                state.currentSrc = deferredLoad();
                deferredLoad = null;
            } else if (state.networkState === 0) {
                // A position set before loading is where playback starts.
                var start = state.currentTime;
                selectResource();
                if (start > 0) performSeek(start);
            }
            if (state.error && state.networkState === 3) {
                return Promise.reject(new DOMException('The element has no supported sources.', 'NotSupportedError'));
            }
            if (usesPlayer) mediaControl('play', 0);
            queueMediaEvent('play');
            if (state.readyState < 3) {
                if (state.readyState >= 1) {
                    queueMediaEvent('waiting');
                }
                return new Promise(function(resolve, reject) {
                    pendingPlayResolvers.push({ resolve: resolve, reject: reject });
                });
            }
            if (state.readyState >= 3) queueMediaEvent('playing');
            return Promise.resolve();
        };
        m.pause = function() {
            autoplaying = false;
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
        // The document may not have its URL yet. Script can also get here first.
        scheduleMediaTask(function() {
            if (state.networkState === 0 && !state.srcObject && (state.src || el.querySelector('source'))) selectResource();
        }, 0);
    };

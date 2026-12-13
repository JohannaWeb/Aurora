    // -----------------------------------------------------------------------
    // W3C Media Session API (MediaMetadata + navigator.mediaSession)
    // -----------------------------------------------------------------------
    (function() {
        var VALID_ACTIONS = {
            play: true, pause: true, stop: true,
            seekbackward: true, seekforward: true, seekto: true,
            previoustrack: true, nexttrack: true, skipad: true,
            togglemicrophone: true, togglecamera: true, hangup: true,
            togglecapture: true, enterpictureinpicture: true
        };

        function MediaMetadata(init) {
            init = init || {};
            this.title = init.title !== undefined ? String(init.title) : '';
            this.artist = init.artist !== undefined ? String(init.artist) : '';
            this.album = init.album !== undefined ? String(init.album) : '';
            var art = [];
            if (Array.isArray(init.artwork)) {
                for (var i = 0; i < init.artwork.length; i++) {
                    var item = init.artwork[i];
                    if (item && typeof item === 'object') {
                        art.push({
                            src: item.src !== undefined ? String(item.src) : '',
                            sizes: item.sizes !== undefined ? String(item.sizes) : '',
                            type: item.type !== undefined ? String(item.type) : ''
                        });
                    }
                }
            }
            this.artwork = art;
        }
        globalThis.MediaMetadata = MediaMetadata;

        function MediaSession() {
            this._metadata = null;
            this._playbackState = 'none';
            this._handlers = Object.create(null);
            this._positionState = null;
        }
        Object.defineProperty(MediaSession.prototype, 'metadata', {
            get: function() { return this._metadata; },
            set: function(v) {
                if (v === null || v === undefined) {
                    this._metadata = null;
                    return;
                }
                if (!(v instanceof MediaMetadata)) {
                    throw new TypeError('Failed to set \'metadata\' on \'MediaSession\': value is not a MediaMetadata.');
                }
                this._metadata = v;
            },
            enumerable: true,
            configurable: true
        });
        Object.defineProperty(MediaSession.prototype, 'playbackState', {
            get: function() { return this._playbackState; },
            set: function(v) {
                var s = String(v);
                if (s === 'none' || s === 'paused' || s === 'playing') {
                    this._playbackState = s;
                }
            },
            enumerable: true,
            configurable: true
        });
        MediaSession.prototype.setActionHandler = function(action, handler) {
            var key = String(action);
            if (!VALID_ACTIONS[key]) {
                throw new TypeError('Failed to execute \'setActionHandler\' on \'MediaSession\': invalid action \'' + key + '\'.');
            }
            if (handler === null || handler === undefined) {
                delete this._handlers[key];
                return;
            }
            if (typeof handler !== 'function') {
                throw new TypeError('Failed to execute \'setActionHandler\' on \'MediaSession\': handler is not a function.');
            }
            this._handlers[key] = handler;
        };
        MediaSession.prototype.setPositionState = function(state) {
            if (state === undefined || state === null || (typeof state === 'object' && Object.keys(state).length === 0)) {
                this._positionState = null;
                return;
            }
            var duration = state.duration !== undefined ? Number(state.duration) : Infinity;
            var playbackRate = state.playbackRate !== undefined ? Number(state.playbackRate) : 1.0;
            var position = state.position !== undefined ? Number(state.position) : 0.0;
            if (isNaN(duration) || duration < 0) {
                throw new TypeError('Invalid MediaPositionState duration.');
            }
            if (!isFinite(playbackRate) || playbackRate === 0) {
                throw new TypeError('Invalid MediaPositionState playbackRate.');
            }
            if (!isFinite(position) || position < 0 || position > duration) {
                throw new TypeError('Invalid MediaPositionState position.');
            }
            this._positionState = {
                duration: duration,
                playbackRate: playbackRate,
                position: position
            };
        };
        MediaSession.prototype.setMicrophoneActive = function() {};
        MediaSession.prototype.setCameraActive = function() {};
        globalThis.MediaSession = MediaSession;

        var session = new MediaSession();
        navigator.mediaSession = session;

        function findActiveMediaElement() {
            var fs = document.fullscreenElement;
            if (fs) {
                if (fs.localName === 'video' || fs.localName === 'audio') return fs;
                if (typeof fs.querySelector === 'function') {
                    var inner = fs.querySelector('video, audio');
                    if (inner) return inner;
                }
            }
            var list = document.querySelectorAll ? document.querySelectorAll('video, audio') : [];
            var candidate = null;
            for (var i = 0; i < list.length; i++) {
                var el = list[i];
                if (!el.paused && !el.ended) return el;
                if (!candidate && (el.currentSrc || el.readyState > 0)) candidate = el;
            }
            return candidate || (list.length ? list[0] : null);
        }

        function invokeSessionHandler(name, details) {
            var fn = session._handlers[name];
            if (typeof fn !== 'function') return false;
            try { fn(details || { action: name }); } catch (e) {}
            return true;
        }

        // Dispatches hardware media keys and fallback player shortcuts to
        // navigator.mediaSession handlers first, then directly to the active
        // <video>/<audio> element.
        globalThis.__aurora_trigger_media_action__ = function(action) {
            var media = findActiveMediaElement();
            if (action === 'playpause') {
                var playing = media ? (!media.paused && !media.ended) : (session._playbackState === 'playing');
                var mapped = playing ? 'pause' : 'play';
                if (invokeSessionHandler(mapped, { action: mapped })) return true;
                if (!media) return false;
                if (playing) media.pause();
                else media.play().catch(function() {});
                return true;
            }
            if (action === 'play' || action === 'pause' || action === 'stop'
                || action === 'nexttrack' || action === 'previoustrack') {
                if (invokeSessionHandler(action, { action: action })) return true;
                if (!media) return false;
                if (action === 'play') { media.play().catch(function() {}); return true; }
                if (action === 'pause') { media.pause(); return true; }
                if (action === 'stop') { media.pause(); media.currentTime = 0; return true; }
                return false;
            }
            if (action === 'seekbackward' || action === 'seekforward'
                || action === 'seekbackward10' || action === 'seekforward10') {
                var offset = (action === 'seekbackward10' || action === 'seekforward10') ? 10 : 5;
                var sessionAction = action.indexOf('backward') >= 0 ? 'seekbackward' : 'seekforward';
                if (invokeSessionHandler(sessionAction, { action: sessionAction, seekOffset: offset })) return true;
                if (!media) return false;
                var delta = sessionAction === 'seekbackward' ? -offset : offset;
                var next = Math.max(0, (media.currentTime || 0) + delta);
                if (isFinite(media.duration) && media.duration >= 0) {
                    next = Math.min(next, media.duration);
                }
                media.currentTime = next;
                return true;
            }
            if (action === 'mute') {
                if (!media) return false;
                media.muted = !media.muted;
                return true;
            }
            if (action === 'volumeup' || action === 'volumedown') {
                if (!media) return false;
                var step = action === 'volumeup' ? 0.05 : -0.05;
                var vol = Math.max(0, Math.min(1, (media.volume || 0) + step));
                media.volume = Math.round(vol * 100) / 100;
                if (vol > 0 && media.muted) media.muted = false;
                return true;
            }
            if (action === 'fullscreen') {
                if (document.fullscreenElement) {
                    document.exitFullscreen().catch(function() {});
                    return true;
                }
                if (!media) return false;
                var target = media.closest ? (media.closest('.html5-video-player') || media) : media;
                if (typeof target.requestFullscreen === 'function') {
                    target.requestFullscreen().catch(function() {});
                    return true;
                }
                return false;
            }
            return false;
        };
    })();
    navigator.serviceWorker = {
        register: function() { return Promise.reject(new Error('no service worker support')); },
        getRegistration: function() { return Promise.resolve(undefined); },
        getRegistrations: function() { return Promise.resolve([]); },
        addEventListener: function() {}, removeEventListener: function() {},
        controller: null,
        ready: new Promise(function() {})
    };

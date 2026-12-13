    // Element decoration — called from the native bridge for every element
    // wrapper. Installs per-element JS APIs that are simpler here than native.
    globalThis.__aurora_decorate_element__ = function(el) {
        // The native classList bridge returns an array-like snapshot; DOMTokenList
        // is iterable, and YouTube spreads it in its element-name diagnostics.
        // Most wrappers inherit these through HTMLElement -> Node -> EventTarget,
        // but template/shadow stamping can surface older wrappers whose prototype
        // chain was established before the JS skeletons existed. Keep event
        // delivery available on the instance so Polymer-ready code can safely
        // attach listeners to stamped ids.
        if (typeof el.addEventListener !== 'function' && globalThis.EventTarget) {
            el.addEventListener = EventTarget.prototype.addEventListener;
            el.removeEventListener = EventTarget.prototype.removeEventListener;
            el.dispatchEvent = EventTarget.prototype.dispatchEvent;
        }
        installMetrics(el);
        el.animate = function(keyframes, options) {
            var effect = new KeyframeEffect(el, keyframes, options);
            return createAnimationStub(effect, document.timeline || null);
        };
        el.getAnimations = function() { return []; };
        el.scrollIntoView = function() {};
        el.scrollTo = function() {};
        el.scrollBy = function() {};
        if (typeof el.click !== 'function') {
            el.click = performElementClick;
        }
        el.releasePointerCapture = function() {};
        el.setPointerCapture = function() {};
        el.hasPointerCapture = function() { return false; };
    };

    // Canvas decoration — called from the native bridge for every <canvas>
    // wrapper. Stub 2D/WebGL contexts so probing code proceeds (no real pixels).
    globalThis.__aurora_install_canvas__ = function(el) {
        var noop = function() {};
        var ctx2d = {
            canvas: el, fillStyle: '#000', strokeStyle: '#000', font: '10px sans-serif',
            globalAlpha: 1, lineWidth: 1, textAlign: 'start', textBaseline: 'alphabetic',
            save: noop, restore: noop, scale: noop, rotate: noop, translate: noop,
            transform: noop, setTransform: noop, resetTransform: noop,
            clearRect: noop, fillRect: noop, strokeRect: noop,
            beginPath: noop, closePath: noop, moveTo: noop, lineTo: noop,
            bezierCurveTo: noop, quadraticCurveTo: noop, arc: noop, arcTo: noop,
            ellipse: noop, rect: noop, fill: noop, stroke: noop, clip: noop,
            isPointInPath: function() { return false; },
            drawImage: noop, createLinearGradient: function() { return { addColorStop: noop }; },
            createRadialGradient: function() { return { addColorStop: noop }; },
            createPattern: function() { return null; },
            fillText: noop, strokeText: noop,
            measureText: function(s) { return { width: String(s).length * 6 }; },
            getImageData: function(x, y, w, h) {
                return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
            },
            putImageData: noop,
            createImageData: function(w, h) {
                return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
            },
            getLineDash: function() { return []; }, setLineDash: noop
        };
        el.width = parseFloat(el.getAttribute('width')) || 300;
        el.height = parseFloat(el.getAttribute('height')) || 150;
        el.getContext = function(kind) {
            return (kind === '2d') ? ctx2d : null;
        };
        el.toDataURL = function() { return 'data:,'; };
        el.toBlob = function(cb) { if (typeof cb === 'function') queueMicrotask(function() { cb(null); }); };
        el.transferControlToOffscreen = function() { return el; };
    };

    // MediaError + HTMLMediaElement state constants (W3C HTML / MSE)
    if (typeof globalThis.MediaError !== 'function') {
        function MediaError(code, message) {
            this.code = code || 0;
            this.message = message || '';
        }
        MediaError.MEDIA_ERR_ABORTED = 1;
        MediaError.MEDIA_ERR_NETWORK = 2;
        MediaError.MEDIA_ERR_DECODE = 3;
        MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED = 4;
        MediaError.prototype.MEDIA_ERR_ABORTED = 1;
        MediaError.prototype.MEDIA_ERR_NETWORK = 2;
        MediaError.prototype.MEDIA_ERR_DECODE = 3;
        MediaError.prototype.MEDIA_ERR_SRC_NOT_SUPPORTED = 4;
        globalThis.MediaError = MediaError;
    }
    if (typeof globalThis.HTMLMediaElement === 'function') {
        var mediaConsts = {
            HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2,
            HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4,
            NETWORK_EMPTY: 0, NETWORK_IDLE: 1, NETWORK_LOADING: 2, NETWORK_NO_SOURCE: 3
        };
        Object.keys(mediaConsts).forEach(function(k) {
            globalThis.HTMLMediaElement[k] = mediaConsts[k];
            if (globalThis.HTMLMediaElement.prototype) {
                globalThis.HTMLMediaElement.prototype[k] = mediaConsts[k];
            }
        });
    }

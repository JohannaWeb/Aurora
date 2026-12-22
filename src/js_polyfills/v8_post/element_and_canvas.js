    // Element decoration — called from the native bridge for every element
    // wrapper. Installs per-element JS APIs that are simpler here than native.
    __aurora.__aurora_decorate_element__ = function(el) {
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
        if (typeof el.click !== 'function') {
            el.click = performElementClick;
        }
    };
    // <https://drafts.csswg.org/web-animations-1/#extensions-to-the-element-interface>
    Element.prototype.animate = function animate(keyframes, options) {
        var effect = new KeyframeEffect(this, keyframes, options);
        return createAnimationStub(effect, document.timeline || null);
    };
    Element.prototype.getAnimations = function getAnimations() { return []; };

    // Canvas decoration — called from the native bridge for every <canvas>
    // wrapper. Stub 2D/WebGL contexts so probing code proceeds (no real pixels).
    __aurora.__aurora_install_canvas__ = function(el) {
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

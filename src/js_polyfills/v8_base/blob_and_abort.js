    globalThis.Blob = function Blob(parts, opts) {
        var chunks = [];
        var total = 0;
        if (parts != null) {
            var list = Array.from(parts);
            var encoder = new TextEncoder();
            for (var i = 0; i < list.length; i++) {
                var part = list[i];
                var bytes;
                if (part instanceof ArrayBuffer) {
                    bytes = new Uint8Array(part);
                } else if (ArrayBuffer.isView(part)) {
                    bytes = new Uint8Array(part.buffer, part.byteOffset, part.byteLength);
                } else if (part instanceof Blob && part._bytes instanceof Uint8Array) {
                    bytes = part._bytes;
                } else {
                    bytes = encoder.encode(String(part));
                }
                chunks.push(bytes);
                total += bytes.byteLength;
            }
        }
        var combined = new Uint8Array(total);
        var offset = 0;
        for (var j = 0; j < chunks.length; j++) {
            combined.set(chunks[j], offset);
            offset += chunks[j].byteLength;
        }
        this._bytes = combined;
        this.size = total;
        var rawType = (opts && opts.type != null) ? String(opts.type).toLowerCase() : '';
        this.type = /^[\x20-\x7e]*$/.test(rawType) ? rawType : '';
    };
    Blob.prototype.arrayBuffer = function() {
        var b = this._bytes || new Uint8Array(0);
        return Promise.resolve(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength));
    };
    Blob.prototype.bytes = function() {
        var b = this._bytes || new Uint8Array(0);
        return Promise.resolve(new Uint8Array(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength)));
    };
    Blob.prototype.text = function() {
        var b = this._bytes || new Uint8Array(0);
        return Promise.resolve(new TextDecoder().decode(b));
    };
    Blob.prototype.slice = function(start, end, contentType) {
        var b = this._bytes || new Uint8Array(0);
        var len = b.byteLength;
        var relStart = start == null ? 0 : (start < 0 ? Math.max(len + start, 0) : Math.min(start, len));
        var relEnd = end == null ? len : (end < 0 ? Math.max(len + end, 0) : Math.min(end, len));
        var sub = relEnd > relStart ? b.subarray(relStart, relEnd) : new Uint8Array(0);
        return new Blob([sub], { type: contentType || '' });
    };
    Blob.prototype.stream = function() {
        var b = this._bytes || new Uint8Array(0);
        var copy = new Uint8Array(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength));
        return new ReadableStream({
            start: function(controller) {
                if (copy.byteLength > 0) controller.enqueue(copy);
                controller.close();
            }
        });
    };
    globalThis.File = function File(parts, name, opts) {
        globalThis.Blob.call(this, parts, opts);
        this.name = name || '';
        this.lastModified = Date.now();
    };
    File.prototype = Object.create(Blob.prototype);
    File.prototype.constructor = File;

    globalThis.FormData = function FormData() {
        var m = {};
        this.append = function(k, v) { m[k] = v; };
        this.set = function(k, v) { m[k] = v; };
        this.get = function(k) { return k in m ? m[k] : null; };
        this.has = function(k) { return k in m; };
        this.delete = function(k) { delete m[k]; };
        this.forEach = function(fn) { for (var k in m) fn(m[k], k, this); };
    };

    globalThis.WebSocket = function WebSocket(url) {
        this.url = String(url);
        this.readyState = 3; // CLOSED — no socket backend
        this.bufferedAmount = 0;
        this.send = function() {};
        this.close = function() {};
        this.addEventListener = function() {};
        this.removeEventListener = function() {};
        this.onopen = null; this.onclose = null; this.onerror = null; this.onmessage = null;
    };
    WebSocket.CONNECTING = 0; WebSocket.OPEN = 1; WebSocket.CLOSING = 2; WebSocket.CLOSED = 3;

    // AbortController / AbortSignal. YouTube's kevlar_base bundle references
    // `AbortSignal` during init (fetch + scheduler plumbing); without it the
    // main module throws a ReferenceError before ytd-app boots. Built on the
    // real EventTarget above so 'abort' listeners actually fire. DOMException
    // is referenced lazily because it's a host-provided global that may not
    // exist; we fall back to a named Error when it's missing.
    if (typeof globalThis.AbortSignal !== 'function') {
        function makeAbortError(message, name) {
            message = message || 'signal is aborted without reason';
            name = name || 'AbortError';
            if (typeof globalThis.DOMException === 'function') {
                return new DOMException(message, name);
            }
            var err = new Error(message);
            err.name = name;
            return err;
        }

        function fireAbort(signal, reason) {
            if (signal.aborted) return;
            signal.aborted = true;
            signal.reason = reason === undefined ? makeAbortError() : reason;
            var event;
            try {
                event = typeof globalThis.Event === 'function'
                    ? new Event('abort')
                    : { type: 'abort' };
            } catch (e) {
                event = { type: 'abort' };
            }
            if (typeof signal.onabort === 'function') {
                try { signal.onabort.call(signal, event); } catch (e) {}
            }
            try { signal.dispatchEvent(event); } catch (e) {}
        }

        function AbortSignal() {
            EventTarget.call(this);
            this.aborted = false;
            this.reason = undefined;
            this.onabort = null;
        }
        AbortSignal.prototype = Object.create(EventTarget.prototype);
        AbortSignal.prototype.constructor = AbortSignal;
        AbortSignal.prototype.throwIfAborted = function() {
            if (this.aborted) throw this.reason;
        };

        AbortSignal.abort = function(reason) {
            var signal = new AbortSignal();
            signal.aborted = true;
            signal.reason = reason === undefined ? makeAbortError() : reason;
            return signal;
        };
        AbortSignal.timeout = function(ms) {
            var signal = new AbortSignal();
            setTimeout(function() {
                fireAbort(signal, makeAbortError('signal timed out', 'TimeoutError'));
            }, ms);
            return signal;
        };
        AbortSignal.any = function(signals) {
            var result = new AbortSignal();
            var list = Array.prototype.slice.call(signals || []);
            for (var i = 0; i < list.length; i++) {
                if (list[i] && list[i].aborted) {
                    fireAbort(result, list[i].reason);
                    return result;
                }
            }
            list.forEach(function(s) {
                if (s && typeof s.addEventListener === 'function') {
                    s.addEventListener('abort', function() { fireAbort(result, s.reason); });
                }
            });
            return result;
        };

        function AbortController() {
            this.signal = new AbortSignal();
        }
        AbortController.prototype.abort = function(reason) {
            fireAbort(this.signal, reason);
        };

        globalThis.AbortSignal = AbortSignal;
        globalThis.AbortController = AbortController;
    }
})();

globalThis.XMLHttpRequest = function() {
    this.readyState = 0;
    this.status = 0;
    this.statusText = "";
    this.responseURL = "";
    this.responseText = "";
    this.response = null;
    this.responseType = "";
    this.onreadystatechange = null;
    this.onload = null;
    this.onerror = null;
    this.onabort = null;
    this.onprogress = null;
    this.onloadstart = null;
    this.onloadend = null;
    this._listeners = {};
    this._requestHeaders = __aurora.__aurora_make_headers__('request');
    this._responseHeaders = __aurora.__aurora_decode_headers__();
    this._inFlight = false;
    this._abortController = null;
    this._sendSeq = 0;
    this.withCredentials = false;
};
globalThis.XMLHttpRequest.prototype._cancelInFlight = function() {
    this._sendSeq++;
    this._inFlight = false;
    var ctrl = this._abortController;
    this._abortController = null;
    if (ctrl) ctrl.abort();
    var sid = this._streamId;
    this._streamId = null;
    if (sid != null && typeof __aurora.__aurora_fetch_abort__ === 'function') {
        try { __aurora.__aurora_fetch_abort__(sid); } catch (e) {}
    }
};
globalThis.XMLHttpRequest.prototype.open = function(method, url, async) {
    this._cancelInFlight();
    this._method = method;
    this._url = url;
    this._async = async !== false;
    this.status = 0;
    this.statusText = "";
    this.responseURL = "";
    this.responseText = "";
    this.response = null;
    this._requestHeaders = __aurora.__aurora_make_headers__('request');
    this._responseHeaders = __aurora.__aurora_decode_headers__();
    this.readyState = 1;
};
globalThis.XMLHttpRequest.prototype._emit = function(type, extra) {
    var evt = { type: type, target: this, currentTarget: this };
    if (extra) {
        for (var k in extra) evt[k] = extra[k];
    }
    var listeners = this._listeners && this._listeners[type] ? this._listeners[type].slice() : [];
    for (var i = 0; i < listeners.length; i++) {
        try { listeners[i].call(this, evt); } catch (e) {}
    }
    var handler = this['on' + type];
    if (typeof handler === 'function') {
        try { handler.call(this, evt); } catch (e) {}
    }
};
globalThis.XMLHttpRequest.prototype.send = function(body) {
    var self = this;
    var seq = ++this._sendSeq;
    var method = (this._method || 'GET').toUpperCase();
    var url = __aurora_request_url__(this._url || '');
    var requestBody = __aurora_request_body__(body);
    var requestHeaders = __aurora.__aurora_encode_headers__(this._requestHeaders);
    if (__aurora.__aurora_debug_youtube__) {
        console.log('[yt-net] xhr ' + method + ' ' + url);
    }
    function finish(result) {
        if (seq !== self._sendSeq) return;
        self._responseHeaders = __aurora.__aurora_decode_headers__(result && result.headers);
        if (result && result.ok && result.streaming) {
            self.status = Number(result.status) || 0;
            self.statusText = result.statusText != null ? String(result.statusText) : "";
            self.responseURL = url;
            var contentLength = Number(self._responseHeaders.get("content-length") || 0);
            var computable = contentLength > 0;
            var streamId = result.id;
            var rt = self.responseType || "";
            var chunks = [];
            var loaded = 0;
            self._streamId = streamId;
            self.readyState = 2;
            self._emit('readystatechange');
            if (seq !== self._sendSeq) return;
            function readNext() {
                if (seq !== self._sendSeq) return;
                var chunk;
                try { chunk = __aurora.__aurora_fetch_read__(streamId); }
                catch (e) {
                    self._streamId = null;
                    finish({ ok: false, status: 0, error: String(e) });
                    return;
                }
                if (chunk === null) {
                    setTimeout(readNext, 4);
                    return;
                }
                if (chunk.error) {
                    self._streamId = null;
                    finish({ ok: false, status: 0, error: chunk.error });
                    return;
                }
                if (chunk.done) {
                    self._streamId = null;
                    self._inFlight = false;
                    self._abortController = null;
                    var out = new Uint8Array(loaded);
                    var offset = 0;
                    for (var i = 0; i < chunks.length; i++) {
                        out.set(chunks[i], offset);
                        offset += chunks[i].byteLength;
                    }
                    if (rt === "arraybuffer") {
                        self.response = out.buffer;
                        self.responseText = "";
                    } else if (rt === "blob") {
                        var contentType = self._responseHeaders.get("content-type") || "";
                        self.response = new Blob([out.buffer], { type: contentType });
                        self.responseText = "";
                    } else {
                        self.responseText = __aurora_utf8_decoder__.decode(out);
                        if (rt === "json") {
                            try { self.response = JSON.parse(self.responseText || "null"); }
                            catch (e) { self.response = null; }
                        } else {
                            self.response = self.responseText;
                        }
                    }
                    var finalProgress = { lengthComputable: true, loaded: loaded, total: loaded };
                    self.readyState = 4;
                    self._emit('readystatechange');
                    if (seq !== self._sendSeq) return;
                    self._emit('load', finalProgress);
                    self._emit('loadend', finalProgress);
                    return;
                }
                var piece = new Uint8Array(chunk.bytes);
                chunks.push(piece);
                loaded += piece.byteLength;
                if (rt === "" || rt === "text") {
                    self.responseText += __aurora_utf8_decoder__.decode(piece, { stream: true });
                    self.response = self.responseText;
                }
                self.readyState = 3;
                self._emit('readystatechange');
                if (seq !== self._sendSeq) return;
                self._emit('progress', {
                    lengthComputable: computable,
                    loaded: loaded,
                    total: computable ? contentLength : 0
                });
                if (seq !== self._sendSeq) return;
                setTimeout(readNext, 0);
            }
            readNext();
            return;
        }
        self._inFlight = false;
        self._abortController = null;
        self._streamId = null;
        if (result && result.ok) {
            self.status = Number(result.status) || 0;
            self.statusText = result.statusText != null ? String(result.statusText) : "";
            self.responseURL = url;
            var rt = self.responseType || "";
            var bytes = null;
            var byteLen = 0;
            if (rt === "arraybuffer" || rt === "blob") {
                bytes = __aurora_result_bytes__(result);
                byteLen = bytes.byteLength;
                self.responseText = "";
            } else {
                self.responseText = __aurora_result_text__(result);
                byteLen = result.bodyBytes instanceof ArrayBuffer
                    ? result.bodyBytes.byteLength
                    : self.responseText.length;
            }
            self.readyState = 2;
            self._emit('readystatechange');
            if (seq !== self._sendSeq) return;
            self.readyState = 3;
            self._emit('readystatechange');
            if (seq !== self._sendSeq) return;
            var progress = { lengthComputable: true, loaded: byteLen, total: byteLen };
            self._emit('progress', progress);
            if (seq !== self._sendSeq) return;
            if (rt === "arraybuffer") {
                self.response = bytes;
            } else if (rt === "blob") {
                var contentType = self._responseHeaders.get("content-type") || "";
                self.response = new Blob([bytes], { type: contentType });
            } else if (rt === "json") {
                try { self.response = JSON.parse(self.responseText || "null"); }
                catch (e) { self.response = null; }
            } else {
                self.response = self.responseText;
            }
            if (__aurora.__aurora_debug_youtube__) {
                console.log('[yt-net] xhr-done status=' + self.status +
                    ' bytes=' + byteLen + ' ' + url);
            }
            self.readyState = 4;
            self._emit('readystatechange');
            if (seq !== self._sendSeq) return;
            self._emit('load', progress);
            self._emit('loadend', progress);
        } else {
            self.readyState = 4;
            self.status = result && result.status ? result.status : 0;
            self.statusText = "";
            self.responseText = "";
            self.response = null;
            if (__aurora.__aurora_debug_youtube__) {
                console.log('[yt-net] xhr-fail status=' + self.status +
                    ' error=' + (result && result.error ? result.error : '') + ' ' + url);
            }
            self._emit('readystatechange');
            if (seq !== self._sendSeq) return;
            self._emit('error');
            self._emit('loadend');
        }
    }

    if (this._async === false) {
        var result = null;
        try {
            result = __aurora.__aurora_fetch_sync__(url, method, requestBody, requestHeaders,
                this.withCredentials ? 'include' : 'same-origin');
        } catch (error) {
            result = { ok: false, status: 0, error: String(error) };
        }
        finish(result);
        return;
    }
    var ctrl = typeof AbortController === 'function' ? new AbortController() : null;
    this._inFlight = true;
    this._abortController = ctrl;
    __aurora_request_async__(url, method, requestBody, requestHeaders, ctrl ? ctrl.signal : null,
        this.withCredentials ? 'include' : 'same-origin').then(
        finish,
        function(error) {
            if (seq !== self._sendSeq) return;
            finish({ ok: false, status: 0, error: String(error) });
        }
    );
};
globalThis.XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
    if (this.readyState !== 1) return;
    try { this._requestHeaders.append(name, value); }
    catch (e) { throw new DOMException(e.message, 'SyntaxError'); }
};
globalThis.XMLHttpRequest.prototype.getResponseHeader = function(name) {
    try { return this._responseHeaders.get(name); }
    catch (e) { return null; }
};
globalThis.XMLHttpRequest.prototype.getAllResponseHeaders = function() {
    var lines = [];
    this._responseHeaders.forEach(function(value, name) {
        lines.push(name + ': ' + value);
    });
    return lines.length ? lines.join('\r\n') + '\r\n' : '';
};
globalThis.XMLHttpRequest.prototype.abort = function() {
    var wasInFlight = this._inFlight;
    this._cancelInFlight();
    if (wasInFlight) {
        this.readyState = 4;
        this.status = 0;
        this.statusText = "";
        this.responseText = "";
        this.response = null;
        this._emit('readystatechange');
        this._emit('abort');
        this._emit('loadend');
    }
    this.readyState = 0;
};
globalThis.XMLHttpRequest.prototype.addEventListener = function(type, listener) {
    if (typeof listener !== 'function') return;
    (this._listeners[type] || (this._listeners[type] = [])).push(listener);
};
globalThis.XMLHttpRequest.prototype.removeEventListener = function(type, listener) {
    var list = this._listeners && this._listeners[type];
    if (!list) return;
    this._listeners[type] = list.filter(function(fn) { return fn !== listener; });
};
globalThis.XMLHttpRequest.UNSENT = 0;
globalThis.XMLHttpRequest.OPENED = 1;
globalThis.XMLHttpRequest.HEADERS_RECEIVED = 2;
globalThis.XMLHttpRequest.LOADING = 3;
globalThis.XMLHttpRequest.DONE = 4;

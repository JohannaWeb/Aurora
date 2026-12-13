// ---------------------------------------------------------------
// SourceBuffer (backed 1:1 by Rust SourceBufferProcessor)
// ---------------------------------------------------------------
var nextSourceBufferId = 1;
var nextUniqueTrackId = 1;
function SourceBuffer(mediaSource, mimeType) {
    this._id = nextSourceBufferId++;
    this._mediaSource = mediaSource;
    this._mimeType = mimeType;
    this._mode = 'segments';
    this._updating = false;
    this._timestampOffset = 0;
    this._appendWindowStart = 0;
    this._appendWindowEnd = Infinity;
    this._hasInit = false;
    this._pendingOp = null;
    this._cachedBuffered = null;
    this.audioTracks = new AudioTrackList();
    this.videoTracks = new VideoTrackList();
    this.textTracks = [];
    this.onupdatestart = null;
    this.onupdate = null;
    this.onupdateend = null;
    this.onerror = null;
    this.onabort = null;
}
SourceBuffer.prototype = Object.create(EventTarget.prototype);
SourceBuffer.prototype.constructor = SourceBuffer;
defineToStringTag(SourceBuffer.prototype, 'SourceBuffer');

function requireAttachedNotUpdating(sb, method) {
    if (!sb._mediaSource) {
        throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
    }
    if (sb._updating) {
        throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer is still processing an append or remove.', 'InvalidStateError');
    }
}

SourceBuffer.prototype._getRanges = function() {
    if (!this._mediaSource || !this._mediaSource._mediaElement) return [];
    return globalThis.__aurora_mse_sb_buffered__(this._mediaSource._mediaElement, this._id) || [];
};

Object.defineProperty(SourceBuffer.prototype, 'mode', {
    get: function() { return this._mode; },
    set: function(v) {
        var s = String(v);
        if (s !== 'segments' && s !== 'sequence') {
            return;
        }
        requireAttachedNotUpdating(this, 'mode');
        if (this._mediaSource._readyState === 'ended') {
            this._mediaSource._reopen();
        }
        if (this._mediaSource._mediaElement) {
            var ok = globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'mode', s);
            if (!ok) {
                throw new DOMException('Failed to set \'mode\' on \'SourceBuffer\': Cannot change mode while parsing a media segment.', 'InvalidStateError');
            }
        }
        this._mode = s;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'updating', {
    get: function() { return this._updating; },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'buffered', {
    get: function() {
        if (!this._mediaSource) {
            throw new DOMException('This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
        }
        var next = normalizeRanges(this._getRanges());
        if (this._cachedBuffered) {
            var prev = this._cachedBuffered._ranges;
            if (prev.length === next.length) {
                var same = true;
                for (var i = 0; i < prev.length; i++) {
                    if (prev[i][0] !== next[i][0] || prev[i][1] !== next[i][1]) {
                        same = false;
                        break;
                    }
                }
                if (same) return this._cachedBuffered;
            }
        }
        this._cachedBuffered = new TimeRanges(next);
        return this._cachedBuffered;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'timestampOffset', {
    get: function() { return this._timestampOffset; },
    set: function(v) {
        var n = Number(v);
        if (!isFinite(n)) throw new TypeError('timestampOffset must be finite');
        requireAttachedNotUpdating(this, 'timestampOffset');
        if (this._mediaSource._readyState === 'ended') {
            this._mediaSource._reopen();
        }
        if (this._mediaSource._mediaElement) {
            var ok = globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'timestampOffset', n);
            if (!ok) {
                throw new DOMException('Failed to set \'timestampOffset\' on \'SourceBuffer\': Cannot change timestampOffset while parsing a media segment.', 'InvalidStateError');
            }
        }
        this._timestampOffset = n;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'appendWindowStart', {
    get: function() { return this._appendWindowStart; },
    set: function(v) {
        var n = Number(v);
        if (!isFinite(n) || n < 0 || n >= this._appendWindowEnd) {
            throw new TypeError('Invalid appendWindowStart');
        }
        requireAttachedNotUpdating(this, 'appendWindowStart');
        if (this._mediaSource._mediaElement) {
            globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowStart', n);
        }
        this._appendWindowStart = n;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'appendWindowEnd', {
    get: function() { return this._appendWindowEnd; },
    set: function(v) {
        var n = Number(v);
        if (isNaN(n) || n <= this._appendWindowStart) {
            throw new TypeError('Invalid appendWindowEnd');
        }
        requireAttachedNotUpdating(this, 'appendWindowEnd');
        if (this._mediaSource._mediaElement) {
            globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowEnd', n);
        }
        this._appendWindowEnd = n;
    },
    enumerable: true,
    configurable: true
});

SourceBuffer.prototype.appendBuffer = function(data) {
    requireAttachedNotUpdating(this, 'appendBuffer');
    if (typeof SharedArrayBuffer === 'function'
        && (data instanceof SharedArrayBuffer
            || (ArrayBuffer.isView(data) && data.buffer instanceof SharedArrayBuffer))) {
        throw new TypeError('Failed to execute \'appendBuffer\' on \'SourceBuffer\': SharedArrayBuffer is not allowed.');
    }
    var bytes;
    if (data instanceof ArrayBuffer) {
        bytes = data.byteLength === 0 ? new Uint8Array(0) : new Uint8Array(data.slice(0));
    } else if (ArrayBuffer.isView(data)) {
        bytes = data.byteLength === 0
            ? new Uint8Array(0)
            : new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength));
    } else {
        throw new TypeError('Failed to execute \'appendBuffer\' on \'SourceBuffer\': parameter 1 is not of type \'(ArrayBuffer or ArrayBufferView)\'.');
    }
    var ms = this._mediaSource;
    if (ms._readyState === 'ended') {
        ms._reopen();
    }
    // W3C MSE §3.5.4 Prepare Append + §3.5.12 Coded Frame Eviction
    if (ms._mediaElement) {
        var hasSpace = globalThis.__aurora_mse_sb_prepare_append__(ms._mediaElement, this._id, bytes.byteLength);
        if (!hasSpace) {
            throw new DOMException('Failed to execute \'appendBuffer\' on \'SourceBuffer\': The SourceBuffer is full, and cannot free space to append additional buffers.', 'QuotaExceededError');
        }
    }
    this._updating = true;
    var op = { aborted: false };
    this._pendingOp = op;
    var self = this;

    queueEvent(this, 'updatestart');
    queueTask(function() {
        if (op.aborted || !self._mediaSource) return;

        var res = ms._mediaElement
            ? globalThis.__aurora_mse_sb_append__(ms._mediaElement, self._id, bytes)
            : null;

        if (res && res.appendError) {
            // W3C MSE §3.5.3 Append Error Algorithm
            self._updating = false;
            self._pendingOp = null;
            queueEvent(self, 'error');
            queueEvent(self, 'updateend');
            if (ms._readyState === 'open') {
                ms.endOfStream('decode');
            }
            return;
        }

        if (res) {
            if (res.timestampOffsetUpdated && typeof res.timestampOffset === 'number' && isFinite(res.timestampOffset)) {
                self._timestampOffset = res.timestampOffset;
            }
            if (res.initReceived) {
                var el = ms._mediaElement;
                if (!self._hasInit) {
                    self._hasInit = true;
                    var newTracks = res.newTracks || [];
                    var audioCount = 0;
                    var videoCount = 0;
                    for (var t = 0; t < newTracks.length; t++) {
                        if (newTracks[t].type === 'audio') audioCount++;
                        else if (newTracks[t].type === 'video') videoCount++;
                    }
                    for (var ti = 0; ti < newTracks.length; ti++) {
                        var info = newTracks[ti];
                        var tid = String(info.id);
                        if (el && el.audioTracks && el.audioTracks.getTrackById(tid)) {
                            tid = String(nextUniqueTrackId++) + '-' + tid;
                        } else if (el && el.videoTracks && el.videoTracks.getTrackById(tid)) {
                            tid = String(nextUniqueTrackId++) + '-' + tid;
                        }
                        if (info.type === 'audio') {
                            var kindA = audioCount === 1 ? 'main' : '';
                            var at = new AudioTrack(tid, kindA, '', info.language || '', self);
                            if (el && el.audioTracks) {
                                at._mediaTrackList = el.audioTracks;
                                if (el.audioTracks.length === 0) at._enabled = true;
                                self.audioTracks._addTrack(at);
                                el.audioTracks._addTrack(at);
                            } else {
                                at._enabled = self.audioTracks.length === 0;
                                self.audioTracks._addTrack(at);
                            }
                        } else if (info.type === 'video') {
                            var kindV = videoCount === 1 ? 'main' : '';
                            var vt = new VideoTrack(tid, kindV, '', info.language || '', self);
                            if (el && info.width > 0 && info.height > 0 && el.videoWidth === 0) {
                                el.videoWidth = info.width;
                                el.videoHeight = info.height;
                            }
                            if (el && el.videoTracks) {
                                vt._mediaTrackList = el.videoTracks;
                                if (el.videoTracks.length === 0) vt._selected = true;
                                self.videoTracks._addTrack(vt);
                                el.videoTracks._addTrack(vt);
                            } else {
                                vt._selected = self.videoTracks.length === 0;
                                self.videoTracks._addTrack(vt);
                            }
                        }
                    }
                    ms._syncActiveSourceBuffers();
                }
                if (isNaN(ms._duration)) {
                    ms._duration = (typeof res.initDuration === 'number' && res.initDuration > 0)
                        ? res.initDuration
                        : Infinity;
                }
            }
            if (typeof res.highestEnd === 'number' && isFinite(ms._duration) && res.highestEnd > ms._duration) {
                ms._duration = res.highestEnd;
            }
        }

        self._updating = false;
        self._pendingOp = null;
        ms._notifyElementUpdate(self._hasInit);
        queueEvent(self, 'update');
        queueEvent(self, 'updateend');
    });
};

SourceBuffer.prototype.remove = function(start, end) {
    var s = +start;
    var e = +end;
    if (!isFinite(s)) throw new TypeError('remove start must be finite');
    requireAttachedNotUpdating(this, 'remove');
    var duration = this._mediaSource.duration;
    if (isNaN(duration) || s < 0 || s > duration || isNaN(e) || e <= s) {
        throw new TypeError('Failed to execute \'remove\' on \'SourceBuffer\': Invalid remove range.');
    }
    var ms = this._mediaSource;
    if (ms._readyState === 'ended') {
        ms._reopen();
    }
    this._updating = true;
    var op = { removing: true, aborted: false };
    this._pendingOp = op;
    var self = this;

    queueEvent(this, 'updatestart');
    queueTask(function() {
        if (op.aborted || !self._mediaSource) return;

        if (ms._mediaElement) {
            globalThis.__aurora_mse_sb_remove_range__(ms._mediaElement, self._id, s, e);
        }

        self._updating = false;
        self._pendingOp = null;
        ms._notifyElementUpdate(self._hasInit);
        queueEvent(self, 'update');
        queueEvent(self, 'updateend');
    });
};

SourceBuffer.prototype.abort = function() {
    if (!this._mediaSource || this._mediaSource._readyState !== 'open') {
        throw new DOMException('Failed to execute \'abort\' on \'SourceBuffer\': The parent media source is not open.', 'InvalidStateError');
    }
    if (this._pendingOp && this._pendingOp.removing) {
        throw new DOMException('Range removal is in progress.', 'InvalidStateError');
    }
    if (this._updating) {
        if (this._pendingOp) this._pendingOp.aborted = true;
        this._pendingOp = null;
        this._updating = false;
        queueEvent(this, 'abort');
        queueEvent(this, 'updateend');
    }
    if (this._mediaSource._mediaElement) {
        globalThis.__aurora_mse_sb_abort__(this._mediaSource._mediaElement, this._id);
        globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowStart', 0);
        globalThis.__aurora_mse_sb_set_prop__(this._mediaSource._mediaElement, this._id, 'appendWindowEnd', Infinity);
    }
    this._appendWindowStart = 0;
    this._appendWindowEnd = Infinity;
};

SourceBuffer.prototype.changeType = function(type) {
    var mime = arguments.length ? String(type) : '';
    if (!mime) {
        throw new TypeError('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided is empty.');
    }
    requireAttachedNotUpdating(this, 'changeType');
    if (!MediaSource.isTypeSupported(mime)) {
        throw new DOMException('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
    }
    if (this._mediaSource._readyState === 'ended') {
        this._mediaSource._reopen();
    }
    if (this._mediaSource._mediaElement) {
        var ok = globalThis.__aurora_mse_sb_change_type__(this._mediaSource._mediaElement, this._id, mime);
        if (!ok) {
            throw new DOMException('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
        }
    }
    this._mimeType = mime;
};

// ---------------------------------------------------------------
// SourceBuffer (backed 1:1 by Rust SourceBufferProcessor)
// ---------------------------------------------------------------
var nextSourceBufferId = 1;
var nextUniqueTrackId = 1;
function SourceBuffer() {
    illegalConstructor();
}
function makeSourceBuffer(mediaSource, mimeType) {
    return make(SourceBuffer, {
        id: nextSourceBufferId++,
        mediaSource: mediaSource,
        mimeType: mimeType,
        mode: 'segments',
        updating: false,
        timestampOffset: 0,
        appendWindowStart: 0,
        appendWindowEnd: Infinity,
        hasInit: false,
        pendingOp: null,
        cachedBuffered: null,
        audioTracks: new AudioTrackList(),
        videoTracks: new VideoTrackList()
    });
}
SourceBuffer.prototype = Object.create(EventTarget.prototype);
SourceBuffer.prototype.constructor = SourceBuffer;
defineToStringTag(SourceBuffer.prototype, 'SourceBuffer');
defineHandlers(SourceBuffer.prototype, ['onupdatestart', 'onupdate', 'onupdateend', 'onerror', 'onabort']);

function requireAttachedNotUpdating(sb, method) {
    if (!slot(sb).mediaSource) {
        throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
    }
    if (slot(sb).updating) {
        throw new DOMException('Failed to execute \'' + method + '\' on \'SourceBuffer\': This SourceBuffer is still processing an append or remove.', 'InvalidStateError');
    }
}

function bufferedRanges(sb) {
    if (!slot(sb).mediaSource || !slot(slot(sb).mediaSource).mediaElement) return [];
    return __aurora.__aurora_mse_sb_buffered__(slot(slot(sb).mediaSource).mediaElement, slot(sb).id) || [];
}

Object.defineProperty(SourceBuffer.prototype, 'mode', {
    get: function() { return slot(this).mode; },
    set: function(v) {
        var s = String(v);
        if (s !== 'segments' && s !== 'sequence') {
            return;
        }
        requireAttachedNotUpdating(this, 'mode');
        if (slot(slot(this).mediaSource).readyState === 'ended') {
            reopen(slot(this).mediaSource);
        }
        if (slot(slot(this).mediaSource).mediaElement) {
            var ok = __aurora.__aurora_mse_sb_set_prop__(slot(slot(this).mediaSource).mediaElement, slot(this).id, 'mode', s);
            if (!ok) {
                throw new DOMException('Failed to set \'mode\' on \'SourceBuffer\': Cannot change mode while parsing a media segment.', 'InvalidStateError');
            }
        }
        slot(this).mode = s;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'updating', {
    get: function() { return slot(this).updating; },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'buffered', {
    get: function() {
        if (!slot(this).mediaSource) {
            throw new DOMException('This SourceBuffer has been removed from the parent media source.', 'InvalidStateError');
        }
        var next = normalizeRanges(bufferedRanges(this));
        if (slot(this).cachedBuffered) {
            var prev = slot(slot(this).cachedBuffered).ranges;
            if (prev.length === next.length) {
                var same = true;
                for (var i = 0; i < prev.length; i++) {
                    if (prev[i][0] !== next[i][0] || prev[i][1] !== next[i][1]) {
                        same = false;
                        break;
                    }
                }
                if (same) return slot(this).cachedBuffered;
            }
        }
        slot(this).cachedBuffered = makeTimeRanges(next);
        return slot(this).cachedBuffered;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'timestampOffset', {
    get: function() { return slot(this).timestampOffset; },
    set: function(v) {
        var n = Number(v);
        if (!isFinite(n)) throw new TypeError('timestampOffset must be finite');
        requireAttachedNotUpdating(this, 'timestampOffset');
        if (slot(slot(this).mediaSource).readyState === 'ended') {
            reopen(slot(this).mediaSource);
        }
        if (slot(slot(this).mediaSource).mediaElement) {
            var ok = __aurora.__aurora_mse_sb_set_prop__(slot(slot(this).mediaSource).mediaElement, slot(this).id, 'timestampOffset', n);
            if (!ok) {
                throw new DOMException('Failed to set \'timestampOffset\' on \'SourceBuffer\': Cannot change timestampOffset while parsing a media segment.', 'InvalidStateError');
            }
        }
        slot(this).timestampOffset = n;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'appendWindowStart', {
    get: function() { return slot(this).appendWindowStart; },
    set: function(v) {
        var n = Number(v);
        if (!isFinite(n) || n < 0 || n >= slot(this).appendWindowEnd) {
            throw new TypeError('Invalid appendWindowStart');
        }
        requireAttachedNotUpdating(this, 'appendWindowStart');
        if (slot(slot(this).mediaSource).mediaElement) {
            __aurora.__aurora_mse_sb_set_prop__(slot(slot(this).mediaSource).mediaElement, slot(this).id, 'appendWindowStart', n);
        }
        slot(this).appendWindowStart = n;
    },
    enumerable: true,
    configurable: true
});
Object.defineProperty(SourceBuffer.prototype, 'appendWindowEnd', {
    get: function() { return slot(this).appendWindowEnd; },
    set: function(v) {
        var n = Number(v);
        if (isNaN(n) || n <= slot(this).appendWindowStart) {
            throw new TypeError('Invalid appendWindowEnd');
        }
        requireAttachedNotUpdating(this, 'appendWindowEnd');
        if (slot(slot(this).mediaSource).mediaElement) {
            __aurora.__aurora_mse_sb_set_prop__(slot(slot(this).mediaSource).mediaElement, slot(this).id, 'appendWindowEnd', n);
        }
        slot(this).appendWindowEnd = n;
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
    var ms = slot(this).mediaSource;
    if (slot(ms).readyState === 'ended') {
        reopen(ms);
    }
    // W3C MSE §3.5.4 Prepare Append + §3.5.12 Coded Frame Eviction
    if (slot(ms).mediaElement) {
        var hasSpace = __aurora.__aurora_mse_sb_prepare_append__(slot(ms).mediaElement, slot(this).id, bytes.byteLength);
        if (!hasSpace) {
            throw new DOMException('Failed to execute \'appendBuffer\' on \'SourceBuffer\': The SourceBuffer is full, and cannot free space to append additional buffers.', 'QuotaExceededError');
        }
    }
    slot(this).updating = true;
    var op = { aborted: false };
    slot(this).pendingOp = op;
    var self = this;

    queueEvent(this, 'updatestart');
    queueTask(function() {
        if (op.aborted || !slot(self).mediaSource) return;

        var res = slot(ms).mediaElement
            ? __aurora.__aurora_mse_sb_append__(slot(ms).mediaElement, slot(self).id, bytes)
            : null;

        if (res && res.appendError) {
            // W3C MSE §3.5.3 Append Error Algorithm
            slot(self).updating = false;
            slot(self).pendingOp = null;
            queueEvent(self, 'error');
            queueEvent(self, 'updateend');
            if (slot(ms).readyState === 'open') {
                ms.endOfStream('decode');
            }
            return;
        }

        if (res) {
            if (res.timestampOffsetUpdated && typeof res.timestampOffset === 'number' && isFinite(res.timestampOffset)) {
                slot(self).timestampOffset = res.timestampOffset;
            }
            if (res.initReceived) {
                var el = slot(ms).mediaElement;
                var elT = el ? mediaTracks(el) : null;
                if (!slot(self).hasInit) {
                    slot(self).hasInit = true;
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
                        if (elT && elT.audio.getTrackById(tid)) {
                            tid = String(nextUniqueTrackId++) + '-' + tid;
                        } else if (elT && elT.video.getTrackById(tid)) {
                            tid = String(nextUniqueTrackId++) + '-' + tid;
                        }
                        if (info.type === 'audio') {
                            var kindA = audioCount === 1 ? 'main' : '';
                            var at = new AudioTrack(tid, kindA, '', info.language || '', self);
                            if (elT) {
                                slot(at).mediaTrackList = elT.audio;
                                if (elT.audio.length === 0) slot(at).enabled = true;
                                addTrack(slot(self).audioTracks, at);
                                addTrack(elT.audio, at);
                            } else {
                                slot(at).enabled = slot(self).audioTracks.length === 0;
                                addTrack(slot(self).audioTracks, at);
                            }
                        } else if (info.type === 'video') {
                            var kindV = videoCount === 1 ? 'main' : '';
                            var vt = new VideoTrack(tid, kindV, '', info.language || '', self);
                            if (el && info.width > 0 && info.height > 0 && el.videoWidth === 0) {
                                __aurora.__aurora_media_set_size__(el, info.width, info.height);
                            }
                            if (elT) {
                                slot(vt).mediaTrackList = elT.video;
                                if (elT.video.length === 0) slot(vt).selected = true;
                                addTrack(slot(self).videoTracks, vt);
                                addTrack(elT.video, vt);
                            } else {
                                slot(vt).selected = slot(self).videoTracks.length === 0;
                                addTrack(slot(self).videoTracks, vt);
                            }
                        }
                    }
                    syncActiveSourceBuffers(ms);
                }
                if (isNaN(slot(ms).duration)) {
                    slot(ms).duration = (typeof res.initDuration === 'number' && res.initDuration > 0)
                        ? res.initDuration
                        : Infinity;
                }
            }
            if (typeof res.highestEnd === 'number' && isFinite(slot(ms).duration) && res.highestEnd > slot(ms).duration) {
                slot(ms).duration = res.highestEnd;
            }
        }

        slot(self).updating = false;
        slot(self).pendingOp = null;
        notifyElementUpdate(ms, slot(self).hasInit);
        queueEvent(self, 'update');
        queueEvent(self, 'updateend');
    });
};

SourceBuffer.prototype.remove = function(start, end) {
    var s = +start;
    var e = +end;
    if (!isFinite(s)) throw new TypeError('remove start must be finite');
    requireAttachedNotUpdating(this, 'remove');
    var duration = slot(this).mediaSource.duration;
    if (isNaN(duration) || s < 0 || s > duration || isNaN(e) || e <= s) {
        throw new TypeError('Failed to execute \'remove\' on \'SourceBuffer\': Invalid remove range.');
    }
    var ms = slot(this).mediaSource;
    if (slot(ms).readyState === 'ended') {
        reopen(ms);
    }
    slot(this).updating = true;
    var op = { removing: true, aborted: false };
    slot(this).pendingOp = op;
    var self = this;

    queueEvent(this, 'updatestart');
    queueTask(function() {
        if (op.aborted || !slot(self).mediaSource) return;

        if (slot(ms).mediaElement) {
            __aurora.__aurora_mse_sb_remove_range__(slot(ms).mediaElement, slot(self).id, s, e);
        }

        slot(self).updating = false;
        slot(self).pendingOp = null;
        notifyElementUpdate(ms, slot(self).hasInit);
        queueEvent(self, 'update');
        queueEvent(self, 'updateend');
    });
};

SourceBuffer.prototype.abort = function() {
    if (!slot(this).mediaSource || slot(slot(this).mediaSource).readyState !== 'open') {
        throw new DOMException('Failed to execute \'abort\' on \'SourceBuffer\': The parent media source is not open.', 'InvalidStateError');
    }
    if (slot(this).pendingOp && slot(this).pendingOp.removing) {
        throw new DOMException('Range removal is in progress.', 'InvalidStateError');
    }
    if (slot(this).updating) {
        if (slot(this).pendingOp) slot(this).pendingOp.aborted = true;
        slot(this).pendingOp = null;
        slot(this).updating = false;
        queueEvent(this, 'abort');
        queueEvent(this, 'updateend');
    }
    if (slot(slot(this).mediaSource).mediaElement) {
        __aurora.__aurora_mse_sb_abort__(slot(slot(this).mediaSource).mediaElement, slot(this).id);
        __aurora.__aurora_mse_sb_set_prop__(slot(slot(this).mediaSource).mediaElement, slot(this).id, 'appendWindowStart', 0);
        __aurora.__aurora_mse_sb_set_prop__(slot(slot(this).mediaSource).mediaElement, slot(this).id, 'appendWindowEnd', Infinity);
    }
    slot(this).appendWindowStart = 0;
    slot(this).appendWindowEnd = Infinity;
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
    if (slot(slot(this).mediaSource).readyState === 'ended') {
        reopen(slot(this).mediaSource);
    }
    if (slot(slot(this).mediaSource).mediaElement) {
        var ok = __aurora.__aurora_mse_sb_change_type__(slot(slot(this).mediaSource).mediaElement, slot(this).id, mime);
        if (!ok) {
            throw new DOMException('Failed to execute \'changeType\' on \'SourceBuffer\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
        }
    }
    slot(this).mimeType = mime;
};

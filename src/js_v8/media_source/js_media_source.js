// ---------------------------------------------------------------
// MediaSource
// ---------------------------------------------------------------
function MediaSource() {
    this._readyState = 'closed';
    this._duration = NaN;
    this._mediaElement = null;
    this._liveSeekableRange = null;
    this.sourceBuffers = new SourceBufferList();
    this.activeSourceBuffers = new SourceBufferList();
    this.onsourceopen = null;
    this.onsourceended = null;
    this.onsourceclose = null;
}
MediaSource.prototype = Object.create(EventTarget.prototype);
MediaSource.prototype.constructor = MediaSource;
defineToStringTag(MediaSource.prototype, 'MediaSource');

MediaSource.isTypeSupported = function(type) {
    if (!arguments.length) throw new TypeError('isTypeSupported requires a type');
    return !!globalThis.__aurora_mse_is_type_supported__(String(type));
};
MediaSource.canConstructInDedicatedWorker = false;

Object.defineProperty(MediaSource.prototype, 'readyState', {
    get: function() { return this._readyState; },
    enumerable: true,
    configurable: true
});
Object.defineProperty(MediaSource.prototype, 'duration', {
    get: function() {
        return this._readyState === 'closed' ? NaN : this._duration;
    },
    set: function(v) {
        var n = Number(v);
        if (isNaN(n) || n < 0) {
            throw new TypeError('Failed to set \'duration\' on \'MediaSource\': The duration provided is invalid.');
        }
        if (this._readyState !== 'open') {
            throw new DOMException('Failed to set \'duration\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
        }
        var items = this.sourceBuffers._items;
        for (var i = 0; i < items.length; i++) {
            if (items[i]._updating) {
                throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
            }
        }
        // W3C MSE §2.4.6 Duration Change Algorithm
        if (this._mediaElement) {
            var bounds = globalThis.__aurora_mse_highest_buffered__(this._mediaElement);
            if (bounds && bounds.length >= 2) {
                var highestStart = bounds[0];
                var highestEnd = bounds[1];
                if (n < highestStart - 1e-6) {
                    throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Setting duration below highest presentation timestamp of any buffered coded frames is disallowed.', 'InvalidStateError');
                }
                if (n < highestEnd) {
                    n = highestEnd;
                }
            }
        }
        this._duration = n;
        this._notifyElementUpdate(false);
        if (this._mediaElement && isFinite(n) && this._mediaElement.currentTime > n) {
            this._mediaElement.currentTime = n;
        }
    },
    enumerable: true,
    configurable: true
});

MediaSource.prototype._reopen = function() {
    if (this._readyState !== 'ended') return;
    this._readyState = 'open';
    if (this._mediaElement) {
        globalThis.__aurora_media_control__(this._mediaElement, 'ended', false);
    }
    queueEvent(this, 'sourceopen');
};

MediaSource.prototype.addSourceBuffer = function(type) {
    var mime = arguments.length ? String(type) : '';
    if (!mime) {
        throw new TypeError('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided is empty.');
    }
    if (!MediaSource.isTypeSupported(mime)) {
        throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
    }
    if (this._readyState !== 'open') {
        throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    var sb = new SourceBuffer(this, mime);
    if (this._mediaElement) {
        var ok = globalThis.__aurora_mse_sb_add__(this._mediaElement, sb._id, mime);
        if (!ok) {
            throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
        }
    }
    this.sourceBuffers._add(sb);
    return sb;
};

SourceBuffer.prototype._removeAllTracks = function(el) {
    var removedEnabledAudio = false;
    var removedSelectedVideo = false;
    var aItems = this.audioTracks._items.slice();
    for (var i = 0; i < aItems.length; i++) {
        var at = aItems[i];
        if (at._enabled) removedEnabledAudio = true;
        at._enabled = false;
        at.sourceBuffer = null;
        at._mediaTrackList = null;
        this.audioTracks._removeTrack(at);
        if (el && el.audioTracks) el.audioTracks._removeTrack(at);
    }
    var vItems = this.videoTracks._items.slice();
    for (var j = 0; j < vItems.length; j++) {
        var vt = vItems[j];
        if (vt._selected) removedSelectedVideo = true;
        vt._selected = false;
        vt.sourceBuffer = null;
        vt._mediaTrackList = null;
        this.videoTracks._removeTrack(vt);
        if (el && el.videoTracks) el.videoTracks._removeTrack(vt);
    }
    if (removedEnabledAudio && el && el.audioTracks) {
        queueEvent(el.audioTracks, 'change');
    }
    if (removedSelectedVideo && el && el.videoTracks) {
        queueEvent(el.videoTracks, 'change');
    }
};

SourceBuffer.prototype._hasActiveTrack = function() {
    for (var i = 0; i < this.audioTracks._items.length; i++) {
        if (this.audioTracks._items[i]._enabled) return true;
    }
    for (var j = 0; j < this.videoTracks._items.length; j++) {
        if (this.videoTracks._items[j]._selected) return true;
    }
    return false;
};

MediaSource.prototype._syncActiveSourceBuffers = function() {
    var all = this.sourceBuffers._items;
    for (var i = 0; i < all.length; i++) {
        var sb = all[i];
        var shouldBeActive = sb._hasInit && sb._hasActiveTrack();
        var isActive = this.activeSourceBuffers._items.indexOf(sb) >= 0;
        if (shouldBeActive && !isActive) {
            this.activeSourceBuffers._add(sb);
        } else if (!shouldBeActive && isActive) {
            this.activeSourceBuffers._remove(sb);
        }
    }
};

MediaSource.prototype.removeSourceBuffer = function(sb) {
    if (!(sb instanceof SourceBuffer)) {
        throw new TypeError('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': parameter 1 is not of type \'SourceBuffer\'.');
    }
    if (this.sourceBuffers._items.indexOf(sb) < 0) {
        throw new DOMException('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': The SourceBuffer provided is not contained in this MediaSource.', 'NotFoundError');
    }
    if (sb._updating) {
        if (sb._pendingOp) sb._pendingOp.aborted = true;
        sb._pendingOp = null;
        sb._updating = false;
        queueEvent(sb, 'abort');
        queueEvent(sb, 'updateend');
    }
    sb._removeAllTracks(this._mediaElement);
    if (this._mediaElement) {
        globalThis.__aurora_mse_sb_remove__(this._mediaElement, sb._id);
    }
    sb._mediaSource = null;
    this.activeSourceBuffers._remove(sb);
    this.sourceBuffers._remove(sb);
};

MediaSource.prototype.endOfStream = function(error) {
    if (error !== undefined && error !== 'network' && error !== 'decode') {
        throw new TypeError('Failed to execute \'endOfStream\' on \'MediaSource\': Invalid error value.');
    }
    if (this._readyState !== 'open') {
        throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    var items = this.sourceBuffers._items;
    for (var i = 0; i < items.length; i++) {
        if (items[i]._updating) {
            throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
        }
    }
    this._readyState = 'ended';
    if (this._mediaElement) {
        globalThis.__aurora_media_control__(this._mediaElement, 'ended', true);
    }
    queueEvent(this, 'sourceended');
    if (!error) {
        this._duration = highestBufferedEnd(items);
        this._notifyElementUpdate(false);
    } else {
        // W3C MSE §2.4.7 End of Stream Algorithm (network / decode error)
        var el = this._mediaElement;
        if (el && typeof el.__aurora_mse_error__ === 'function') {
            el.__aurora_mse_error__(error);
        }
    }
};

MediaSource.prototype.setLiveSeekableRange = function(start, end) {
    if (this._readyState !== 'open') {
        throw new DOMException('Failed to execute \'setLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    var s = Number(start);
    var e = Number(end);
    if (!isFinite(s) || !isFinite(e) || s < 0 || s > e) {
        throw new TypeError('Invalid live seekable range');
    }
    this._liveSeekableRange = [s, e];
};

MediaSource.prototype.clearLiveSeekableRange = function() {
    if (this._readyState !== 'open') {
        throw new DOMException('Failed to execute \'clearLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    this._liveSeekableRange = null;
};

function highestBufferedEnd(buffers) {
    var end = 0;
    for (var i = 0; i < buffers.length; i++) {
        var ranges = buffers[i]._getRanges();
        if (ranges.length) end = Math.max(end, ranges[ranges.length - 1][1]);
    }
    return end;
}

MediaSource.prototype._computeBuffered = function() {
    var active = this.activeSourceBuffers._items;
    var end = highestBufferedEnd(active);
    if (!end) return new TimeRanges([]);
    var acc = [[0, end]];
    for (var i = 0; i < active.length && acc.length; i++) {
        var ranges = active[i]._getRanges();
        if (this._readyState === 'ended' && ranges.length) {
            ranges = ranges.slice();
            var last = ranges.length - 1;
            ranges[last] = [ranges[last][0], end];
        }
        acc = intersectRanges(acc, ranges);
    }
    return new TimeRanges(acc);
};

MediaSource.prototype._notifyElementUpdate = function(initReceived) {
    var el = this._mediaElement;
    if (el && typeof globalThis.__aurora_media_control__ === 'function') {
        if (this._duration >= 0) {
            globalThis.__aurora_media_control__(el, 'duration', this._duration);
        }
        globalThis.__aurora_media_control__(el, 'ended', this._readyState === 'ended');
    }
    if (!el || typeof el.__aurora_mse_update__ !== 'function') return;
    var items = this.activeSourceBuffers._items;
    var anyInit = !!initReceived;
    var anyBuffered = false;
    for (var i = 0; i < items.length; i++) {
        if (items[i]._hasInit) anyInit = true;
        if (items[i]._getRanges().length > 0) anyBuffered = true;
    }
    el.__aurora_mse_update__({
        duration: this._duration,
        hasInit: anyInit,
        hasBuffered: anyBuffered,
        ended: this._readyState === 'ended'
    });
};

MediaSource.prototype._attachToElement = function(el) {
    if (this._readyState !== 'closed' || this._mediaElement) return false;
    this._mediaElement = el;
    this._readyState = 'open';
    var ev = new Event('sourceopen');
    this.dispatchEvent(ev);
    return true;
};

MediaSource.prototype._detach = function() {
    var prevEl = this._mediaElement;
    var items = this.sourceBuffers._items.slice();
    for (var i = 0; i < items.length; i++) {
        if (items[i]._pendingOp) items[i]._pendingOp.aborted = true;
        items[i]._pendingOp = null;
        items[i]._updating = false;
        items[i]._removeAllTracks(prevEl);
        items[i]._mediaSource = null;
    }
    this.activeSourceBuffers._clear();
    this.sourceBuffers._clear();
    this._mediaElement = null;
    this._duration = NaN;
    this._liveSeekableRange = null;
    if (prevEl && typeof globalThis.__aurora_media_control__ === 'function') {
        globalThis.__aurora_media_control__(prevEl, 'detach', 0);
    }
    if (this._readyState !== 'closed') {
        this._readyState = 'closed';
        queueEvent(this, 'sourceclose');
    }
};

globalThis.TimeRanges = TimeRanges;
globalThis.TrackEvent = TrackEvent;
globalThis.AudioTrack = AudioTrack;
globalThis.VideoTrack = VideoTrack;
globalThis.AudioTrackList = AudioTrackList;
globalThis.VideoTrackList = VideoTrackList;
globalThis.SourceBufferList = SourceBufferList;
globalThis.SourceBuffer = SourceBuffer;
globalThis.MediaSource = MediaSource;

// ---------------------------------------------------------------
// Object URL registry (Blob + MediaSource)
// ---------------------------------------------------------------
var objectUrls = new Map();
var nextObjectUrlId = 1;

function createObjectURL(obj) {
    var isMediaSource = obj instanceof MediaSource;
    var isBlob = typeof Blob === 'function' && obj instanceof Blob;
    if (!isMediaSource && !isBlob) {
        throw new TypeError('Failed to execute \'createObjectURL\' on \'URL\': Overload resolution failed.');
    }
    var url = 'blob:aurora/' + (nextObjectUrlId++);
    objectUrls.set(url, obj);
    return url;
}

function revokeObjectURL(url) {
    objectUrls.delete(String(url));
}

if (typeof globalThis.URL === 'function') {
    globalThis.URL.createObjectURL = createObjectURL;
    globalThis.URL.revokeObjectURL = revokeObjectURL;
}
globalThis.__aurora_resolve_object_url__ = function(url) {
    var key = String(url || '');
    return objectUrls.has(key) ? objectUrls.get(key) : null;
};

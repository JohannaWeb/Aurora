var MERGE_EPS = 1e-6;

// Schedule on the window task queue, after the current microtask checkpoint.
var queueTask = globalThis.setTimeout;
function queueEvent(target, name) {
    queueTask(function() { target.dispatchEvent(new Event(name)); }, 0);
}

// The element's track lists, kept by media_element_core.js.
function mediaTracks(el) {
    return __aurora.__aurora_media_tracks__ ? __aurora.__aurora_media_tracks__(el) : null;
}

function defineToStringTag(proto, name) {
    Object.defineProperty(proto, Symbol.toStringTag, {
        value: name,
        configurable: true
    });
}

function normalizeRanges(ranges) {
    if (!ranges || !ranges.length) return [];
    var copy = [];
    for (var i = 0; i < ranges.length; i++) {
        var r = ranges[i];
        if (r && r.length >= 2 && isFinite(r[0]) && isFinite(r[1]) && r[1] >= r[0]) {
            copy.push([Number(r[0]), Number(r[1])]);
        }
    }
    if (!copy.length) return [];
    copy.sort(function(a, b) { return a[0] - b[0] || a[1] - b[1]; });
    var merged = [copy[0]];
    for (var j = 1; j < copy.length; j++) {
        var prev = merged[merged.length - 1];
        var cur = copy[j];
        if (cur[0] <= prev[1] + MERGE_EPS) {
            if (cur[1] > prev[1]) prev[1] = cur[1];
        } else {
            merged.push(cur);
        }
    }
    return merged;
}

function intersectRanges(a, b) {
    var out = [];
    var i = 0, j = 0;
    while (i < a.length && j < b.length) {
        var s = Math.max(a[i][0], b[j][0]);
        var e = Math.min(a[i][1], b[j][1]);
        if (e > s) out.push([s, e]);
        if (a[i][1] < b[j][1]) i++;
        else j++;
    }
    return out;
}

// ---------------------------------------------------------------
// TimeRanges
// ---------------------------------------------------------------
function TimeRanges(ranges) {
    this._ranges = normalizeRanges(ranges);
}
defineToStringTag(TimeRanges.prototype, 'TimeRanges');
Object.defineProperty(TimeRanges.prototype, 'length', {
    get: function() { return this._ranges.length; },
    enumerable: true,
    configurable: true
});
TimeRanges.prototype.start = function(index) {
    var i = Number(index);
    if (!isFinite(i) || i < 0 || Math.floor(i) >= this._ranges.length) {
        throw new DOMException('Failed to execute \'start\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
    }
    return this._ranges[Math.floor(i)][0];
};
TimeRanges.prototype.end = function(index) {
    var i = Number(index);
    if (!isFinite(i) || i < 0 || Math.floor(i) >= this._ranges.length) {
        throw new DOMException('Failed to execute \'end\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
    }
    return this._ranges[Math.floor(i)][1];
};

// ---------------------------------------------------------------
// SourceBufferList
// ---------------------------------------------------------------
function SourceBufferList() {
    this._items = [];
    this.onaddsourcebuffer = null;
    this.onremovesourcebuffer = null;
}
SourceBufferList.prototype = Object.create(EventTarget.prototype);
SourceBufferList.prototype.constructor = SourceBufferList;
defineToStringTag(SourceBufferList.prototype, 'SourceBufferList');
Object.defineProperty(SourceBufferList.prototype, 'length', {
    get: function() { return this._items.length; },
    enumerable: true,
    configurable: true
});
SourceBufferList.prototype._syncIndices = function(prevLen) {
    var len = this._items.length;
    for (var i = 0; i < len; i++) {
        this[i] = this._items[i];
    }
    for (var j = len; j < prevLen; j++) {
        delete this[j];
    }
};
SourceBufferList.prototype._add = function(sb) {
    var prev = this._items.length;
    this._items.push(sb);
    // Both lists follow SourceBuffer creation order, including late activation.
    this._items.sort(function(a, b) { return a._id - b._id; });
    this._syncIndices(prev);
    queueEvent(this, 'addsourcebuffer');
};
SourceBufferList.prototype._remove = function(sb) {
    var idx = this._items.indexOf(sb);
    if (idx < 0) return false;
    var prev = this._items.length;
    this._items.splice(idx, 1);
    this._syncIndices(prev);
    queueEvent(this, 'removesourcebuffer');
    return true;
};
SourceBufferList.prototype._clear = function() {
    var prev = this._items.length;
    this._items.length = 0;
    this._syncIndices(prev);
    if (prev) queueEvent(this, 'removesourcebuffer');
};
SourceBufferList.prototype[Symbol.iterator] = function() {
    var items = this._items.slice();
    var idx = 0;
    return {
        next: function() {
            if (idx < items.length) return { value: items[idx++], done: false };
            return { value: undefined, done: true };
        }
    };
};

// ---------------------------------------------------------------
// TrackEvent, AudioTrack, VideoTrack, AudioTrackList, VideoTrackList
// ---------------------------------------------------------------
function TrackEvent(type, init) {
    var ev = new Event(type, init);
    ev.track = (init && init.track !== undefined) ? init.track : null;
    Object.setPrototypeOf(ev, TrackEvent.prototype);
    return ev;
}
TrackEvent.prototype = Object.create(Event.prototype);
TrackEvent.prototype.constructor = TrackEvent;
defineToStringTag(TrackEvent.prototype, 'TrackEvent');

function queueTrackEvent(target, name, track) {
    queueTask(function() {
        var ev = new TrackEvent(name, { track: track });
        target.dispatchEvent(ev);
    }, 0);
}

function AudioTrack(id, kind, label, language, sourceBuffer) {
    this.id = String(id);
    this.kind = kind || 'main';
    this.label = label || '';
    this.language = language || '';
    this.sourceBuffer = sourceBuffer || null;
    this._enabled = false;
    this._mediaTrackList = null;
}
defineToStringTag(AudioTrack.prototype, 'AudioTrack');
Object.defineProperty(AudioTrack.prototype, 'enabled', {
    get: function() { return this._enabled; },
    set: function(v) {
        var next = !!v;
        if (next === this._enabled) return;
        this._enabled = next;
        if (this._mediaTrackList) {
            queueEvent(this._mediaTrackList, 'change');
        }
        if (this.sourceBuffer && this.sourceBuffer._audioTracks) {
            queueEvent(this.sourceBuffer._audioTracks, 'change');
        }
        if (this.sourceBuffer && this.sourceBuffer._mediaSource) {
            this.sourceBuffer._mediaSource._syncActiveSourceBuffers();
        }
    },
    enumerable: true,
    configurable: true
});

function VideoTrack(id, kind, label, language, sourceBuffer) {
    this.id = String(id);
    this.kind = kind || 'main';
    this.label = label || '';
    this.language = language || '';
    this.sourceBuffer = sourceBuffer || null;
    this._selected = false;
    this._mediaTrackList = null;
}
defineToStringTag(VideoTrack.prototype, 'VideoTrack');
Object.defineProperty(VideoTrack.prototype, 'selected', {
    get: function() { return this._selected; },
    set: function(v) {
        var next = !!v;
        if (next === this._selected) return;
        if (next && this._mediaTrackList) {
            var list = this._mediaTrackList._items;
            for (var i = 0; i < list.length; i++) {
                if (list[i] !== this && list[i]._selected) {
                    list[i]._selected = false;
                }
            }
        }
        this._selected = next;
        if (this._mediaTrackList) {
            queueEvent(this._mediaTrackList, 'change');
        }
        if (this.sourceBuffer && this.sourceBuffer._videoTracks) {
            queueEvent(this.sourceBuffer._videoTracks, 'change');
        }
        if (this.sourceBuffer && this.sourceBuffer._mediaSource) {
            this.sourceBuffer._mediaSource._syncActiveSourceBuffers();
        }
    },
    enumerable: true,
    configurable: true
});

function installTrackListProto(Ctor, tag, isVideo) {
    Ctor.prototype = Object.create(EventTarget.prototype);
    Ctor.prototype.constructor = Ctor;
    defineToStringTag(Ctor.prototype, tag);
    Object.defineProperty(Ctor.prototype, 'length', {
        get: function() { return this._items.length; },
        enumerable: true,
        configurable: true
    });
    if (isVideo) {
        Object.defineProperty(Ctor.prototype, 'selectedIndex', {
            get: function() {
                for (var i = 0; i < this._items.length; i++) {
                    if (this._items[i]._selected) return i;
                }
                return -1;
            },
            enumerable: true,
            configurable: true
        });
    }
    Ctor.prototype._syncIndices = function(prevLen) {
        var len = this._items.length;
        for (var i = 0; i < len; i++) this[i] = this._items[i];
        for (var j = len; j < prevLen; j++) delete this[j];
    };
    Ctor.prototype.getTrackById = function(id) {
        var key = String(id);
        for (var i = 0; i < this._items.length; i++) {
            if (this._items[i].id === key) return this._items[i];
        }
        return null;
    };
    Ctor.prototype._addTrack = function(track) {
        var prev = this._items.length;
        this._items.push(track);
        this._syncIndices(prev);
        queueTrackEvent(this, 'addtrack', track);
    };
    Ctor.prototype._removeTrack = function(track) {
        var idx = this._items.indexOf(track);
        if (idx < 0) return false;
        var prev = this._items.length;
        this._items.splice(idx, 1);
        this._syncIndices(prev);
        queueTrackEvent(this, 'removetrack', track);
        return true;
    };
    Ctor.prototype[Symbol.iterator] = function() {
        var items = this._items.slice();
        var idx = 0;
        return {
            next: function() {
                if (idx < items.length) return { value: items[idx++], done: false };
                return { value: undefined, done: true };
            }
        };
    };
}

function AudioTrackList() {
    this._items = [];
    this.onchange = null;
    this.onaddtrack = null;
    this.onremovetrack = null;
}
installTrackListProto(AudioTrackList, 'AudioTrackList', false);

function VideoTrackList() {
    this._items = [];
    this.onchange = null;
    this.onaddtrack = null;
    this.onremovetrack = null;
}
installTrackListProto(VideoTrackList, 'VideoTrackList', true);

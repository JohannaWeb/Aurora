            function probeCustomElementState(name, el, ctor) {
                if (!globalThis.__aurora_debug_youtube__ || !debugProbeName(name)) return;
                if (!probedTemplateBuild) {
                    probedTemplateBuild = true;
                    try {
                        var ptpl = document.createElement('template');
                        ptpl.innerHTML = '<div><span>probe</span></div>';
                        var pshared = document.createElement('template');
                        var pclone = pshared.content.cloneNode(true);
                        ptpl.content.insertBefore(pclone, ptpl.content.firstChild);
                        trace('template-build-smoke kids=' +
                            (ptpl.content && ptpl.content.childNodes ? ptpl.content.childNodes.length : '?'));
                    } catch (e) { traceError('template-build-smoke', e); }
                    try {
                        var t2 = document.createElement('template');
                        t2.innerHTML = '<div id="a"><span id="b">x</span></div><p id="c">y</p>';
                        var c2 = t2.content;
                        trace('content childNodes.length=' + (c2 && c2.childNodes ? c2.childNodes.length : 'n/a'));
                        var fc2 = c2 && c2.firstChild;
                        trace('content.firstChild=' + (fc2 ? (fc2.tagName || fc2.nodeName) : String(fc2)));
                        if (fc2) {
                            trace('firstChild.nextSibling=' + (fc2.nextSibling ? (fc2.nextSibling.tagName || fc2.nextSibling.nodeName) : String(fc2.nextSibling)));
                            trace('firstChild.parentNode===content=' + (fc2.parentNode === c2));
                        }
                        var clone2 = c2.cloneNode(true);
                        trace('clone.childNodes.length=' + (clone2 && clone2.childNodes ? clone2.childNodes.length : 'n/a'));
                        trace('typeof importNode=' + typeof document.importNode);
                        if (typeof document.importNode === 'function') {
                            var imp2 = document.importNode(c2, true);
                            trace('importNode.childNodes.length=' + (imp2 && imp2.childNodes ? imp2.childNodes.length : 'n/a'));
                        }
                    } catch (e) { traceError('template-content-probe', e); }
                    try {
                        var t3 = document.createElement('template');
                        t3.innerHTML = '<!--css-build:shady--><!--scope--><yt-guide-manager id="guide-service" disabled="[[standalone]]" guide-persistent-and-visible="[[guidePersistentAndVisible]]"></yt-guide-manager><div id="x">y</div>';
                        var c3 = t3.content;
                        trace('comment-prefixed childNodes.length=' + (c3 && c3.childNodes ? c3.childNodes.length : 'n/a'));
                        var fc3 = c3 && c3.firstChild;
                        trace('comment-prefixed firstChild=' + (fc3 ? (fc3.nodeType + ':' + (fc3.tagName || fc3.nodeName)) : String(fc3)));
                        if (fc3) {
                            trace('comment-prefixed firstChild.nextSibling=' + (fc3.nextSibling ? (fc3.nextSibling.nodeType + ':' + (fc3.nextSibling.tagName || fc3.nextSibling.nodeName)) : String(fc3.nextSibling)));
                        }
                        if (c3 && c3.childNodes) {
                            for (var ci = 0; ci < c3.childNodes.length; ci++) {
                                var cn = c3.childNodes[ci];
                                trace('comment-prefixed childNodes[' + ci + ']=' + cn.nodeType + ':' + (cn.tagName || cn.nodeName));
                            }
                        }
                    } catch (e) { traceError('comment-prefixed-probe', e); }
                }
                try {
                    var app = el || (typeof document !== 'undefined' && document.querySelector
                        ? document.querySelector(name)
                        : null);
                    var regCtor = ctor || (globalThis.customElements && typeof customElements.get === 'function'
                        ? customElements.get(name)
                        : null);
                    var mod = typeof document !== 'undefined' && document.querySelector
                        ? document.querySelector('dom-module#' + name)
                        : null;
                    var modTemplate = null;
                    try {
                        modTemplate = mod && typeof mod.querySelector === 'function'
                            ? mod.querySelector('template')
                            : null;
                    } catch (e) {}
                    // Reading `template` can make Polymer cache an own
                    // `_template` on the ctor before templates are wired up;
                    // observe without mutating by undoing a cache we created.
                    var hadOwnTplCache = regCtor && hasOwn.call(regCtor, '_template');
                    var ctorTemplate;
                    try { ctorTemplate = regCtor && regCtor.template; } catch (e) { ctorTemplate = 'THREW:' + e.message; }
                    if (regCtor && !hadOwnTplCache && hasOwn.call(regCtor, '_template')) {
                        try { delete regCtor._template; } catch (e) {}
                    }
                    var ctorOwnTemplate;
                    try { ctorOwnTemplate = regCtor && regCtor._template; } catch (e) { ctorOwnTemplate = 'THREW:' + e.message; }
                    var appTemplate;
                    try { appTemplate = app && app._template; } catch (e) { appTemplate = 'THREW:' + e.message; }
                    var appRoot;
                    try { appRoot = app && app.root; } catch (e) { appRoot = 'THREW:' + e.message; }
                    var appShadowRoot;
                    try { appShadowRoot = app && app.shadowRoot; } catch (e) { appShadowRoot = 'THREW:' + e.message; }
                    var protoTplDesc = 'none';
                    var protoTplValue = 'unread';
                    try {
                        var ptd = regCtor && regCtor.prototype
                            ? Object.getOwnPropertyDescriptor(regCtor.prototype, '_template')
                            : null;
                        if (ptd) {
                            protoTplDesc = ptd.get ? 'getter' : 'value';
                            try {
                                var ptv = ptd.get ? ptd.get.call(app || regCtor.prototype) : ptd.value;
                                protoTplValue = ptv === undefined ? 'undefined' : ptv === null ? 'null' : typeof ptv;
                            } catch (e) { protoTplValue = 'THREW:' + e.message; }
                        }
                    } catch (e) { protoTplDesc = 'THREW:' + e.message; }
                    var staticChain = '';
                    try {
                        var sc = regCtor;
                        var depth = 0;
                        while (sc && sc !== Function.prototype && depth < 8) {
                            var sd = Object.getOwnPropertyDescriptor(sc, 'template');
                            if (sd) {
                                staticChain += (staticChain ? ',' : '') + depth + ':' +
                                    (sd.get ? (sc.__aurora_template_accessor__ ? 'aurora-getter' : 'getter') : 'value');
                                if (sd.get && !sc.__aurora_template_accessor__) {
                                    var hadOwnBefore = hasOwn.call(regCtor, '_template');
                                    var rawResult;
                                    try {
                                        var raw = sd.get.call(regCtor);
                                        rawResult = raw === null ? 'null' : raw === undefined ? 'undefined' : typeof raw;
                                    } catch (e) { rawResult = 'THREW:' + e.message; }
                                    trace('static-template depth=' + depth +
                                        ' raw=' + rawResult +
                                        ' ownTplAfter=' + (hasOwn.call(regCtor, '_template') ? String(regCtor._template) : 'no-own') +
                                        ' src=' + String(sd.get).replace(/\s+/g, ' ').slice(0, 300));
                                    if (!hadOwnBefore && hasOwn.call(regCtor, '_template')) {
                                        try { delete regCtor._template; } catch (e) {}
                                    }
                                }
                            }
                            sc = Object.getPrototypeOf(sc);
                            depth++;
                        }
                        if (!staticChain) staticChain = 'none';
                    } catch (e) { staticChain = 'THREW:' + e.message; }
                    try {
                        var ptd2 = regCtor && regCtor.prototype
                            ? Object.getOwnPropertyDescriptor(regCtor.prototype, '_template')
                            : null;
                        if (ptd2 && ptd2.get) {
                            trace('proto-template-getter src=' + String(ptd2.get).replace(/\s+/g, ' ').slice(0, 300));
                        }
                    } catch (e) {}
                    trace(
                        'probe ' + name +
                        ' app=' + (!!app) +
                        ' ctor=' + (!!regCtor) +
                        ' ctor.template=' + (ctorTemplate === undefined ? 'undefined' : ctorTemplate === null ? 'null' : typeof ctorTemplate) +
                        ' ctor._template=' + (ctorOwnTemplate === undefined ? 'undefined' : ctorOwnTemplate === null ? 'null' : typeof ctorOwnTemplate) +
                        ' app._template=' + (appTemplate === undefined ? 'undefined' : appTemplate === null ? 'null' : typeof appTemplate) +
                        ' app.root=' + (appRoot === undefined ? 'undefined' : appRoot === null ? 'null' : typeof appRoot) +
                        ' app.shadowRoot=' + (appShadowRoot === undefined ? 'undefined' : appShadowRoot === null ? 'null' : typeof appShadowRoot) +
                        ' proto._template=' + protoTplDesc + '/' + protoTplValue +
                        ' staticTemplates=' + staticChain +
                        ' dom-module=' + (!!mod) +
                        ' dom-module-template=' + (!!modTemplate) +
                        ' dom-module-content=' + (!!(modTemplate && modTemplate.content)) +
                        ' dom-module-content-kids=' + (modTemplate && modTemplate.content && modTemplate.content.childNodes ? modTemplate.content.childNodes.length : '?') +
                        ' kids=' + (app && app.children ? app.children.length : '?') +
                        ' enable=' + (app ? typeof app._enableProperties : 'undefined') +
                        ' dataEnabled=' + (app && app.__dataEnabled) +
                        ' dataReady=' + (app && app.__dataReady) +
                        ' ready=' + (app ? typeof app.ready : 'undefined') +
                        ' stamp=' + (app ? typeof app._stampTemplate : 'undefined') +
                        ' attachDom=' + (app ? typeof app._attachDom : 'undefined')
                    );
                } catch (e) {
                    traceError('probe ' + name, e);
                }
            }

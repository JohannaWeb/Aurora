            function installPolymerIdMapHooks(el) {
                if (!el || el.__aurora_id_map_hooks__) return;
                try {
                    Object.defineProperty(el, '__aurora_id_map_hooks__', {
                        value: true,
                        configurable: true
                    });
                } catch (e) {
                    el.__aurora_id_map_hooks__ = true;
                }
                // Polymer resolves template metadata by repeatedly walking the
                // detached fragment returned from document.importNode(). Merely
                // exposing one of those cloned custom elements to JS must not run
                // Aurora's detached-stamp composition path: doing so consumes the
                // fragment while Polymer is still indexing it. Defer construction
                // until indexing finishes, then defer connection until insertion.
                if (typeof el._stampTemplate === 'function' &&
                    !el._stampTemplate.__aurora_connect_suppressed__) {
                    var originalStampTemplate = el._stampTemplate;
                    var wrappedStampTemplate = function() {
                        var traceStamp = !!globalThis.__AURORA_TRACE_STAMP__;
                        var templateInfo = traceStamp ? arguments[1] : null;
                        var traceSourceContent = null;
                        var traceSourceBefore = -1;
                        function templateNodeShape(root) {
                            var out = [], nodes = [root], guard = 0;
                            while (nodes.length && guard++ < 500) {
                                var n = nodes.shift();
                                if (!n) { out.push('undefined'); continue; }
                                out.push((n.localName || n.nodeName || '?') + ':' + n.childNodes.length +
                                    (n.localName === 'template' && n.content ? '/content=' + n.content.childNodes.length : ''));
                                for (var i = 0; i < n.childNodes.length; i++) nodes.push(n.childNodes[i]);
                                if (n.localName === 'template' && n.content) nodes.push(n.content);
                            }
                            return out.join(',');
                        }
                        function templateLinkMismatches(root) {
                            var out = [], nodes = [root], guard = 0;
                            while (nodes.length && guard++ < 500) {
                                var n = nodes.shift();
                                if (!n) continue;
                                var list = [], chain = [], child = n.firstChild, childGuard = 0;
                                for (var i = 0; i < n.childNodes.length; i++) list.push(n.childNodes[i]);
                                while (child && childGuard++ < 200) {
                                    chain.push(child);
                                    child = child.nextSibling;
                                }
                                var differs = list.length !== chain.length;
                                for (var j = 0; !differs && j < list.length; j++) differs = list[j] !== chain[j];
                                if (differs) {
                                    out.push((n.localName || n.nodeName || '?') + ':list=' + list.length +
                                        '/links=' + chain.length + '/first=' + (list[0] && (list[0].localName || list[0].nodeName)) +
                                        '/' + (chain[0] && (chain[0].localName || chain[0].nodeName)));
                                }
                                for (var k = 0; k < list.length; k++) nodes.push(list[k]);
                                if (n.localName === 'template' && n.content) nodes.push(n.content);
                            }
                            return out.join(',');
                        }
                        function stampInfoShape(info) {
                            if (!info || typeof info !== 'object') return String(info);
                            var nodes, infos, firstInfo;
                            try { nodes = info.nodeList; } catch (e) {}
                            try { infos = info.nodeInfoList; } catch (e) {}
                            try { firstInfo = infos && infos[0]; } catch (e) {}
                            return 'nodes=' + (nodes && nodes.length) + '/info=' + (infos && infos.length) +
                                '/first=' + (firstInfo && Object.keys(firstInfo).join('+'));
                        }
                        function stampMappingFailures(info, root) {
                            var infos;
                            try { infos = info && info.nodeInfoList; } catch (e) {}
                            if (!infos || !root) return '';
                            function mapNode(nodeInfo, depth) {
                                if (!nodeInfo || depth > 80) return undefined;
                                // Polymer's root context is { parent: null };
                                // it has no parentIndex and maps directly to
                                // the imported template fragment.
                                if (nodeInfo.parentIndex === undefined) return root;
                                var parent = nodeInfo.parentInfo ? mapNode(nodeInfo.parentInfo, depth + 1) : root;
                                if (!parent) return undefined;
                                var child = parent.firstChild;
                                for (var i = 0; child; child = child.nextSibling, i++) {
                                    if (i === nodeInfo.parentIndex) return child;
                                }
                                return undefined;
                            }
                            var missing = [];
                            for (var i = 0; i < infos.length; i++) {
                                if (!mapNode(infos[i], 0)) {
                                    missing.push(i + ':parentIndex=' + infos[i].parentIndex +
                                        '/parentInfo=' + (infos[i].parentInfo && infos[i].parentInfo.infoIndex) +
                                        '/keys=' + Object.keys(infos[i]).join('+'));
                                }
                            }
                            return missing.join(',');
                        }
                        function nestedStampInfo(info) {
                            var infos;
                            try { infos = info && info.nodeInfoList; } catch (e) {}
                            if (!infos) return '';
                            var out = [];
                            for (var i = 0; i < infos.length; i++) {
                                var nested = infos[i] && infos[i].templateInfo;
                                if (!nested) continue;
                                var source = nested.content;
                                var clone = null;
                                try { clone = document.importNode(source, true); } catch (e) {}
                                out.push(i + ':info=' + (nested.nodeInfoList && nested.nodeInfoList.length) +
                                    '/source=' + templateNodeShape(source) +
                                    '/clone=' + templateNodeShape(clone) +
                                    '/missing=' + stampMappingFailures(nested, clone));
                            }
                            return out.join(' || ');
                        }
                        if (globalThis.__AURORA_TRACE_STAMP__) {
                            var host = '?';
                            try {
                                host = (this && (this.localName ||
                                    (this.hostElement && this.hostElement.localName))) || '?';
                            } catch (e) {}
                            var via = '';
                            try { via = new Error().stack.split('\n').slice(2, 12).join(' < '); }
                            catch (e) {}
                            var argTemplateInfo = arguments[0] && (arguments[0]._templateInfo || arguments[0].__templateInfo);
                            var metadataContent = argTemplateInfo && argTemplateInfo.content;
                            var argumentContent = arguments[0] && (arguments[0].content || arguments[0]);
                            var sourceContent = metadataContent || argumentContent;
                            traceSourceContent = sourceContent;
                            traceSourceBefore = sourceContent && sourceContent.childNodes ? sourceContent.childNodes.length : -1;
                            if (sourceContent && typeof globalThis.MutationObserver === 'function') {
                                try {
                                    var sourceObserver = arguments[0].__aurora_stamp_source_observer__;
                                    if (sourceObserver) {
                                        var priorMutations = sourceObserver.takeRecords();
                                        if (priorMutations.length) {
                                            var summary = [];
                                            for (var mi = 0; mi < priorMutations.length; mi++) {
                                                var rec = priorMutations[mi], removed = [];
                                                for (var ri = 0; ri < rec.removedNodes.length; ri++) {
                                                    var removedNode = rec.removedNodes[ri];
                                                    removed.push(removedNode.localName || removedNode.nodeName || '?');
                                                }
                                                summary.push('target=' + (rec.target.localName || rec.target.nodeName || '?') +
                                                    '/removed=' + removed.join('+') + '/added=' + rec.addedNodes.length);
                                            }
                                            console.log('[stamp-source-prior-mutations] ' + stampTraceId(arguments[0]) +
                                                ' ' + summary.join(','));
                                        }
                                    } else {
                                        sourceObserver = new MutationObserver(function() {});
                                        sourceObserver.observe(sourceContent, { childList: true, subtree: true });
                                        Object.defineProperty(arguments[0], '__aurora_stamp_source_observer__', {
                                            value: sourceObserver, configurable: true
                                        });
                                    }
                                } catch (observerError) {}
                            }
                            var importedContent = null;
                            var importedShape = 'unavailable';
                            try {
                                importedContent = document.importNode(sourceContent, true);
                                importedShape = templateNodeShape(importedContent);
                            } catch (cloneError) { importedShape = 'clone-error:' + cloneError; }
                            console.log('[stamp] ' + host + ' :: ' + via +
                                ' metadata=' + (templateInfo && templateInfo.nodeInfoList && templateInfo.nodeInfoList.length) +
                                ' args=' + arguments.length +
                                ' arg0=' + (arguments[0] && (arguments[0].localName || arguments[0].nodeName || typeof arguments[0])) +
                                ' arg0Id=' + stampTraceId(arguments[0]) +
                                ' arg0Info=' + stampInfoShape(arguments[0] && (arguments[0]._templateInfo || arguments[0].__templateInfo)) +
                                ' infoId=' + stampTraceId(arguments[0] && (arguments[0]._templateInfo || arguments[0].__templateInfo)) +
                                ' arg0Content=' + templateNodeShape(argumentContent) +
                                ' metadataContent=' + templateNodeShape(metadataContent) +
                                ' hostInfo=' + stampInfoShape(this && (this._templateInfo || this.__templateInfo)) +
                                ' mappingFailures=' + stampMappingFailures(arguments[0] && (arguments[0]._templateInfo || arguments[0].__templateInfo), importedContent) +
                                ' nestedInfo=' + nestedStampInfo(arguments[0] && (arguments[0]._templateInfo || arguments[0].__templateInfo)) +
                                ' template=' + templateNodeShape(sourceContent) +
                                ' imported=' + importedShape +
                                ' sourceLinkMismatches=' + templateLinkMismatches(sourceContent) +
                                ' cloneLinkMismatches=' + templateLinkMismatches(importedContent));
                        }
                        // Some YouTube template instances reuse their cached
                        // nodeInfoList after the template's content fragment
                        // has been emptied. The next normal Polymer stamp then
                        // indexes the stale metadata into an empty clone and
                        // attempts to set __dataHost on undefined. Keep one
                        // pristine copy per template and restore it only when
                        // metadata still expects nodes but the source was
                        // consumed between stamp calls.
                        try {
                            var stampTemplate = arguments[0];
                            var stampInfo = arguments[1] || (stampTemplate &&
                                (stampTemplate._templateInfo || stampTemplate.__templateInfo));
                            var source = stampInfo && stampInfo.content ||
                                (stampTemplate && (stampTemplate.content || stampTemplate));
                            var expected = stampInfo && stampInfo.nodeInfoList && stampInfo.nodeInfoList.length || 0;
                            var childCount = source && source.childNodes ? source.childNodes.length : 0;
                            var snapshot = stampTemplateSnapshots && stampTemplateSnapshots.get(stampTemplate);
                            if (childCount && !snapshot && stampTemplateSnapshots) {
                                snapshot = document.importNode(source, true);
                                makeStampSnapshotInert(snapshot);
                                stampTemplateSnapshots.set(stampTemplate, snapshot);
                                if (traceStamp) console.log('[stamp-template-snapshot] ' + stampTraceId(stampTemplate) +
                                    ' source=' + childCount + ' cached=' + (snapshot.childNodes && snapshot.childNodes.length));
                            } else if (!childCount && expected && snapshot) {
                                suppressTrackedConnect++;
                                try {
                                    var restored = document.importNode(snapshot, true);
                                    makeStampSnapshotInert(restored);
                                    while (restored && restored.firstChild) source.appendChild(restored.firstChild);
                                }
                                finally { suppressTrackedConnect--; }
                                if (traceStamp) {
                                    console.log('[stamp-template-restored] ' +
                                        (this.localName || (this.hostElement && this.hostElement.localName) || '?') +
                                        ' expected=' + expected + ' cached=' + (snapshot.childNodes && snapshot.childNodes.length) +
                                        ' restored=' + (source.childNodes && source.childNodes.length) +
                                        ' tree=' + templateNodeShape(source) +
                                        ' missingAfterRestore=' + stampMappingFailures(stampInfo, document.importNode(source, true)));
                                }
                            }
                        } catch (restoreError) {
                            if (traceStamp) console.log('[stamp-template-restore-error] ' + restoreError);
                        }
                        suppressTrackedConnect++;
                        try {
                            var stamped = originalStampTemplate.apply(this, arguments);
                            if (traceStamp) {
                                var missing = [];
                                var stampedNodes = stamped && stamped.nodeList;
                                for (var ni = 0; stampedNodes && ni < stampedNodes.length; ni++) {
                                    if (!stampedNodes[ni]) missing.push(ni);
                                }
                                console.log('[stamp-result] ' + (this.localName || '?') +
                                    ' nodes=' + (stamped && stamped.nodeList && stamped.nodeList.length) +
                                    ' info=' + (stamped && stamped.templateInfo && stamped.templateInfo.nodeInfoList && stamped.templateInfo.nodeInfoList.length) +
                                    ' missing=' + missing.join(',') +
                                    ' sourceKids=' + traceSourceBefore + '->' + (traceSourceContent && traceSourceContent.childNodes ? traceSourceContent.childNodes.length : -1));
                            }
                            return stamped;
                        } catch (error) {
                            if (traceStamp) {
                                console.log('[stamp-error] ' + (this.localName || '?') +
                                    ' nodes=' + (templateInfo && templateInfo.nodeList && templateInfo.nodeList.length) +
                                    ' info=' + (templateInfo && templateInfo.nodeInfoList && templateInfo.nodeInfoList.length) +
                                    ' error=' + error);
                            }
                            throw error;
                        } finally {
                            suppressTrackedConnect--;
                            if (!suppressTrackedConnect) {
                                flushDeferredStampedUpgrades();
                                if (traceStamp && traceSourceContent && traceSourceContent.childNodes &&
                                    traceSourceContent.childNodes.length !== traceSourceBefore) {
                                    console.log('[stamp-source-mutated-after-flush] ' + (this.localName || '?') +
                                        ' kids=' + traceSourceBefore + '->' + traceSourceContent.childNodes.length);
                                }
                            }
                        }
                    };
                    try {
                        Object.defineProperty(wrappedStampTemplate, '__aurora_connect_suppressed__', {
                            value: true,
                            configurable: true
                        });
                    } catch (e) {
                        wrappedStampTemplate.__aurora_connect_suppressed__ = true;
                    }
                    try { el._stampTemplate = wrappedStampTemplate; } catch (e) {}
                }
                if (typeof el._attachDom === 'function' && !el._attachDom.__aurora_id_map_wrapped__) {
                    var originalAttachDom = el._attachDom;
                    var wrappedAttachDom = function() {
                        if (globalThis.__aurora_debug_youtube__ && debugProbeName(this.localName)) {
                            try {
                                var w = (globalThis.ShadyDOM && ShadyDOM.wrap) ? ShadyDOM.wrap(this) : this;
                                trace('attachDom-pre ' + this.localName +
                                    ' wrapIsNode=' + (w === this) +
                                    ' typeof w.attachShadow=' + typeof w.attachShadow +
                                    ' w.shadowRoot=' + String(w.shadowRoot) +
                                    ' typeof this.__shady_attachShadow=' + typeof this.__shady_attachShadow +
                                    ' ownShadyAttach=' + Object.prototype.hasOwnProperty.call(this, '__shady_attachShadow') +
                                    ' this.shadowRoot=' + String(this.shadowRoot) +
                                    ' this.__shady_shadowRoot=' + String(this.__shady_shadowRoot));
                            } catch (e) { traceError('attachDom-pre', e); }
                        }
                        suppressTrackedConnect++;
                        try {
                            return originalAttachDom.apply(this, arguments);
                        } finally {
                            suppressTrackedConnect--;
                            rebuildPolymerIdMap(this);
                            // Re-collect bindings and events from the newly stamped
                            // subtree. Reset the guards so installBindingHooks /
                            // wireEventHandlers re-scan, but _propertiesChanged is
                            // only wrapped once (its own __aurora_binding_wrapped__
                            // flag survives the guard reset).
                            try { delete this.__aurora_bindings_installed__; } catch (e) {}
                            try { delete this.__aurora_events_wired__; } catch (e) {}
                            installBindingHooks(this);
                            wireEventHandlers(this);
                        }
                    };
                    try {
                        Object.defineProperty(wrappedAttachDom, '__aurora_id_map_wrapped__', {
                            value: true,
                            configurable: true
                        });
                    } catch (e) {
                        wrappedAttachDom.__aurora_id_map_wrapped__ = true;
                    }
                    try { el._attachDom = wrappedAttachDom; } catch (e) {}
                }
            }

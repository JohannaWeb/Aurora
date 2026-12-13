            // ── ShadyCSS-lite ────────────────────────────────────────────────
            // Aurora represents shadow DOM in Blitz with synthetic marker nodes
            // rather than native shadow-tree styling. A component's <style> may
            // live inside <dom-module><template>, and its shadow-scoped selectors
            // (:host, ::slotted) do not match the synthetic render tree directly,
            // so components can stamp but render unstyled (collapsed layout boxes).
            //
            // This shim hoists each dom-module's <style> into <head> (light DOM,
            // so it serializes and paints) and rewrites the shadow-scoped
            // selectors to target the flattened tree, scoping rules by the
            // component's tag name so they don't leak across components.
            var shimmedStyleScopes = Object.create(null);

            // ── ShadyCSS-lite instrumentation (Phase 5) ──────────────────────
            // Diagnostics are gated behind AURORA_DEBUG_SHADYCSS (mirrored into
            // globalThis.__aurora_debug_shadycss__ by the runtime bootstrap). The
            // once-per-page warning fires the first time synthetic rewriting runs,
            // regardless of the debug flag, so divergence from native Shadow DOM
            // styling is always surfaced.
            var shadyCssDiagnostics = [];
            var shadyCssWarned = false;
            var shadyCssWarningCount = 0;
            function shadyCssDebugEnabled() { return !!globalThis.__aurora_debug_shadycss__; }
            function shadyCssRecord(entry) {
                if (!shadyCssDebugEnabled()) return;
                shadyCssDiagnostics.push(entry);
                try {
                    console.log('[shadycss] ' + entry.component + ' ' + entry.kind +
                        (entry.from != null ? ' "' + entry.from + '" -> "' + entry.to + '"' : '') +
                        (entry.detail != null ? ' ' + entry.detail : ''));
                } catch (e) {}
            }
            function shadyCssWarnOnce() {
                if (shadyCssWarned) return;
                shadyCssWarned = true;
                shadyCssWarningCount++;
                try {
                    var w = (typeof console !== 'undefined') && (console.warn || console.log);
                    if (w) w.call(console, 'Aurora is using synthetic ShadyCSS-lite rewriting. ' +
                        'Rendering may diverge from native Shadow DOM styling.');
                } catch (e) {}
            }

            // Split `str` on top-level `sep`, ignoring it inside (), [], "", ''.
            function splitTopLevel(str, sep) {
                var out = [], depth = 0, quote = null, start = 0;
                for (var i = 0; i < str.length; i++) {
                    var c = str[i];
                    if (quote) { if (c === quote && str[i - 1] !== '\\') quote = null; continue; }
                    if (c === '"' || c === "'") { quote = c; continue; }
                    if (c === '(' || c === '[') depth++;
                    else if (c === ')' || c === ']') depth--;
                    else if (c === sep && depth === 0) { out.push(str.slice(start, i)); start = i + 1; }
                }
                out.push(str.slice(start));
                return out;
            }

            // Rewrite one complex selector for the flattened (no-shadow) tree.
            function rewriteScopedSelector(sel, tag) {
                sel = sel.trim();
                if (!sel) return sel;
                // Global selectors that define CSS custom properties or resets must
                // not be scoped — scoping :root as `tag :root` matches nothing.
                if (/^:root$|^html$|^body$|\*/.test(sel)) return sel;
                // :host-context(x) y  ->  x tag y   (approx: ancestor context)
                var ctx = sel.match(/^:host-context\(([^)]*)\)\s*([\s\S]*)$/);
                if (ctx) {
                    var rest = ctx[2].trim();
                    return (ctx[1].trim() + ' ' + tag + (rest ? ' ' + rest : '')).trim();
                }
                if (sel.indexOf(':host') !== -1) {
                    // :host(x) -> tagx ; :host -> tag  (combinators preserved)
                    return sel.replace(/:host\(([^)]*)\)/g, tag + '$1').replace(/:host/g, tag);
                }
                if (sel.indexOf('::slotted') !== -1) {
                    // flattened: slotted light children are plain descendants
                    return sel.replace(/::slotted\(([^)]*)\)/g, tag + ' $1');
                }
                // Component-internal rule: scope as a descendant of the host tag.
                return tag + ' ' + sel;
            }

            function rewriteSelectorList(list, tag) {
                return splitTopLevel(list, ',').map(function(s) {
                    var rewritten = rewriteScopedSelector(s, tag);
                    if (shadyCssDebugEnabled() && s.trim() !== rewritten) {
                        shadyCssRecord({ component: tag, kind: 'selector', from: s.trim(), to: rewritten });
                    }
                    return rewritten;
                }).join(', ');
            }

            // Walk top-level rules, rewriting selector preludes. Recurses into
            // @media/@supports; leaves @keyframes/@font-face/@import untouched.
            function scopeCss(css, tag) {
                // Synthetic rewriting is about to run — surface the divergence once.
                shadyCssWarnOnce();
                var out = '', i = 0, n = css.length, prelude = '';
                while (i < n) {
                    var c = css[i];
                    if (c === '{') {
                        var depth = 1, j = i + 1;
                        while (j < n && depth > 0) {
                            if (css[j] === '{') depth++;
                            else if (css[j] === '}') depth--;
                            j++;
                        }
                        var body = css.slice(i + 1, j - 1);
                        var pre = prelude.trim();
                        if (pre.charAt(0) === '@') {
                            var low = pre.toLowerCase();
                            if (low.indexOf('@media') === 0 || low.indexOf('@supports') === 0) {
                                out += pre + '{' + scopeCss(body, tag) + '}';
                            } else {
                                // @keyframes/@font-face/etc. pass through unscoped.
                                if (shadyCssDebugEnabled()) {
                                    shadyCssRecord({ component: tag, kind: 'at-rule-passthrough', detail: pre.split(/\s/)[0] });
                                }
                                out += pre + '{' + body + '}';
                            }
                        } else if (pre) {
                            out += rewriteSelectorList(pre, tag) + '{' + body + '}';
                        } else {
                            out += '{' + body + '}';
                        }
                        prelude = '';
                        i = j;
                    } else {
                        prelude += c;
                        i++;
                    }
                }
                return out + prelude; // keep any trailing @import/;-rule verbatim
            }

            // Expose the pure ShadyCSS-lite rewriters on a namespaced internal
            // hook. These are referenced by Shadow DOM semantics tests and by the
            // Phase 5 ShadyCSS instrumentation; exposing the functions changes no
            // runtime behavior (the live hoist path still calls them directly).
            globalThis.__aurora_shadycss__ = globalThis.__aurora_shadycss__ || {};
            globalThis.__aurora_shadycss__.rewriteSelector = rewriteScopedSelector;
            globalThis.__aurora_shadycss__.scopeCss = scopeCss;
            // Phase 5 instrumentation surface: diagnostics buffer (populated when
            // AURORA_DEBUG_SHADYCSS is on) and the once-per-page warning counter.
            globalThis.__aurora_shadycss__.diagnostics = shadyCssDiagnostics;
            Object.defineProperty(globalThis.__aurora_shadycss__, 'warningCount', {
                configurable: true,
                get: function() { return shadyCssWarningCount; }
            });

            function shimDomModuleStyles(id, tpl) {
                if (!id || shimmedStyleScopes[id]) return;
                var content = tpl && tpl.content;
                if (!content || typeof content.querySelectorAll !== 'function') return;
                var styles;
                try { styles = content.querySelectorAll('style'); } catch (e) { return; }
                if (!styles || !styles.length) return;
                shimmedStyleScopes[id] = true;
                var head = document.head || document.documentElement;
                if (!head) return;
                for (var s = 0; s < styles.length; s++) {
                    var cssText = '';
                    try { cssText = styles[s].textContent || ''; } catch (e) {}
                    // strip comments first so braces/quotes inside them can't
                    // unbalance the rule scanner
                    cssText = cssText.replace(/\/\*[\s\S]*?\*\//g, '');
                    if (!cssText.trim()) continue;
                    var scoped;
                    try {
                        scoped = scopeCss(cssText, id);
                    } catch (e) {
                        shadyCssRecord({ component: id, kind: 'parse-failure', detail: String(e) });
                        scoped = null;
                    }
                    if (!scoped) {
                        shadyCssRecord({ component: id, kind: 'dropped' });
                        continue;
                    }
                    try {
                        var out = document.createElement('style');
                        out.setAttribute('data-style-scope', id);
                        out.textContent = scoped;
                        head.appendChild(out);
                    } catch (e) {}
                }
            }

            function registerDomModule(el) {
                var id = getElementId(el);
                if (!id) return null;
                var tpl = findTemplateForDomModule(el);
                if (!tpl) return null;
                domModules[id] = tpl;
                try { shimDomModuleStyles(id, tpl); } catch (e) {}
                if (globalThis.__aurora_debug_youtube__ && debugProbeName(id)) {
                    trace('dom-module registered ' + id +
                        ' template=' + (!!tpl) +
                        ' content=' + (!!(tpl && tpl.content)) +
                        ' contentKids=' + (tpl && tpl.content && tpl.content.childNodes ? tpl.content.childNodes.length : '?'));
                }
                return tpl;
            }

            var probedTemplateBuild = false;

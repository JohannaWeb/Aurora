            // ── Polymer data-binding shim ─────────────────────────────────────────
            // Scans the stamped light-DOM subtree for [[prop]] / {{prop}} annotations
            // that Polymer's own _bindTemplate left unreplaced (template.content clone
            // gaps in Aurora's flattened model), applies current property values, and
            // re-applies on each _propertiesChanged call so property changes propagate.

            function parseBindingParts(str) {
                var parts = [];
                var re = /\[\[([^\]]+)\]\]|\{\{([^}]+)\}\}/g;
                var last = 0;
                var m;
                while ((m = re.exec(str)) !== null) {
                    if (m.index > last) parts.push({ literal: str.slice(last, m.index) });
                    parts.push({ path: (m[1] || m[2]).trim() });
                    last = m.index + m[0].length;
                }
                if (last < str.length) parts.push({ literal: str.slice(last) });
                return parts.some(function(p) { return p.path; }) ? parts : null;
            }

            function resolveBindingPath(el, path) {
                var segments = path.split('.');
                var obj = (el.__data && segments[0] in el.__data) ? el.__data : el;
                for (var i = 0; i < segments.length && obj != null; i++) {
                    try { obj = obj[segments[i]]; } catch (e) { return undefined; }
                }
                return obj;
            }

            // Split a computed-binding arg list on top-level commas (ignoring
            // commas inside quotes or nested parens).
            function splitBindingArgs(str) {
                var args = [], depth = 0, cur = '', quote = null;
                for (var i = 0; i < str.length; i++) {
                    var ch = str.charAt(i);
                    if (quote) { cur += ch; if (ch === quote) quote = null; continue; }
                    if (ch === '"' || ch === "'") { quote = ch; cur += ch; continue; }
                    if (ch === '(') { depth++; cur += ch; continue; }
                    if (ch === ')') { depth--; cur += ch; continue; }
                    if (ch === ',' && depth === 0) { args.push(cur); cur = ''; continue; }
                    cur += ch;
                }
                if (cur.trim() !== '') args.push(cur);
                return args;
            }

            // Resolve a single computed-binding argument: string/number/boolean
            // literal, or a property path on the element.
            function resolveBindingArg(el, arg) {
                arg = arg.trim();
                if (arg === '') return undefined;
                var c = arg.charAt(0);
                if (c === '"' || c === "'") return arg.slice(1, -1);
                if (arg === 'true') return true;
                if (arg === 'false') return false;
                if (arg === 'null') return null;
                if (arg === 'undefined') return undefined;
                if (/^-?\d+(\.\d+)?$/.test(arg)) return Number(arg);
                return resolveBindingPath(el, arg);
            }

            // Evaluate a binding expression: a plain path (`data.title`), a
            // computed method call (`getSimpleString(data.title)`), with optional
            // leading `!` negation(s).
            function resolveBindingExpr(el, expr) {
                expr = expr.trim();
                var negate = false;
                while (expr.charAt(0) === '!') { negate = !negate; expr = expr.slice(1).trim(); }
                var val;
                var paren = expr.indexOf('(');
                if (paren > 0 && expr.charAt(expr.length - 1) === ')') {
                    var method = expr.slice(0, paren).trim();
                    var argStr = expr.slice(paren + 1, -1).trim();
                    var fn;
                    try { fn = el[method]; } catch (e) { fn = null; }
                    if (typeof fn === 'function') {
                        var args = argStr === '' ? [] : splitBindingArgs(argStr).map(function(a) {
                            return resolveBindingArg(el, a);
                        });
                        try { val = fn.apply(el, args); } catch (e) { val = undefined; }
                    } else {
                        val = undefined;
                    }
                } else {
                    val = resolveBindingPath(el, expr);
                }
                return negate ? !val : val;
            }

            function evalParts(el, parts) {
                var out = '';
                for (var i = 0; i < parts.length; i++) {
                    var p = parts[i];
                    if (p.literal !== undefined) {
                        out += p.literal;
                    } else {
                        var pval = resolveBindingExpr(el, p.path);
                        out += pval == null ? '' : String(pval);
                    }
                }
                return out;
            }

            function collectStampedBindings(el) {
                var bindings = [];
                function walkNode(node, depth) {
                    if (!node || depth > 30) return;
                    var nodeType;
                    try { nodeType = node.nodeType; } catch (e) { return; }
                    if (nodeType === 3) {
                        var raw;
                        try { raw = node.textContent || ''; } catch (e) { return; }
                        var tbp = parseBindingParts(raw);
                        if (tbp) bindings.push({ node: node, kind: 'text', parts: tbp });
                    } else if (nodeType === 1) {
                        var tagName;
                        try { tagName = node.localName || ''; } catch (e) {}
                        var isCE = tagName && tagName.indexOf('-') >= 0 && tagName !== el.localName;
                        var nodeAttrs;
                        try { nodeAttrs = node.attributes; } catch (e) {}
                        if (nodeAttrs) {
                            for (var ai = 0; ai < nodeAttrs.length; ai++) {
                                try {
                                    var attr = nodeAttrs[ai];
                                    var attrParts = parseBindingParts(attr.value);
                                    if (attrParts) {
                                        var aname = attr.name;
                                        var isBool = aname.charAt(aname.length - 1) === '$';
                                        bindings.push({
                                            node: node, kind: 'attr',
                                            attrName: isBool ? aname.slice(0, -1) : aname,
                                            isBool: isBool, parts: attrParts
                                        });
                                    }
                                } catch (e) {}
                            }
                        }
                        if (!isCE) {
                            var wchild;
                            try { wchild = node.firstChild; } catch (e) {}
                            while (wchild) {
                                walkNode(wchild, depth + 1);
                                try { wchild = wchild.nextSibling; } catch (e) { break; }
                            }
                        }
                    }
                }
                var root;
                try { root = el.root || el.shadowRoot || el.__shady_shadowRoot || el; } catch (e) { root = el; }
                var sc;
                try { sc = root.firstChild; } catch (e) {}
                while (sc) {
                    walkNode(sc, 0);
                    try { sc = sc.nextSibling; } catch (e) { break; }
                }
                return bindings;
            }

            function applyStampedBindings(el, bindings) {
                if (!bindings || !bindings.length) return;
                for (var bi = 0; bi < bindings.length; bi++) {
                    var b = bindings[bi];
                    try {
                        var bval = evalParts(el, b.parts);
                        if (b.kind === 'text') {
                            b.node.textContent = bval;
                        } else if (b.isBool) {
                            var falsy = !bval || bval === 'false';
                            if (falsy) { try { b.node.removeAttribute(b.attrName); } catch (e) {} }
                            else { try { b.node.setAttribute(b.attrName, ''); } catch (e) {} }
                        } else {
                            try { b.node.setAttribute(b.attrName, bval); } catch (e) {}
                        }
                    } catch (e) {}
                }
            }

            function installBindingHooks(el) {
                if (!el || el.__aurora_bindings_installed__) return;
                try {
                    Object.defineProperty(el, '__aurora_bindings_installed__', {
                        value: true, configurable: true
                    });
                } catch (e) { el.__aurora_bindings_installed__ = true; }
                var bindings = collectStampedBindings(el);
                if (!bindings.length) return;
                try {
                    Object.defineProperty(el, '__aurora_bindings__', {
                        value: bindings, configurable: true, writable: true
                    });
                } catch (e) { el.__aurora_bindings__ = bindings; }
                applyStampedBindings(el, bindings);
                if (typeof el._propertiesChanged === 'function'
                        && !el._propertiesChanged.__aurora_binding_wrapped__) {
                    var origPc = el._propertiesChanged;
                    var wrappedPc = function(currentProps, changedProps, oldProps) {
                        var r = origPc.apply(this, arguments);
                        try { applyStampedBindings(this, this.__aurora_bindings__); } catch (e) {}
                        return r;
                    };
                    try {
                        Object.defineProperty(wrappedPc, '__aurora_binding_wrapped__', {
                            value: true, configurable: true
                        });
                    } catch (e) {}
                    try { el._propertiesChanged = wrappedPc; } catch (e) {}
                }
            }

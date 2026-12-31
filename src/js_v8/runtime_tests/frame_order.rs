//! `window[i]`, `window.length` and frames by name.

use super::{V8Runtime, blank_dom};

#[test]
fn frames_are_listed_in_tree_order_and_found_by_name() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const section = document.createElement('section');
            const frame = (name, parent, before = null) => {
                const it = document.createElement('iframe');
                it.name = name;
                return parent.insertBefore(it, before);
            };
            document.body.append(document.createElement('p'), section);
            const last = frame('twin', document.body);
            const inner = frame('inner', section);
            const first = frame('first', document.body, document.body.firstChild);
            const listed = () => Array.from(window, it => it.frameElement);
            const is = (...expected) => {
                const found = listed();
                return found.length === expected.length &&
                    expected.every((it, i) => it === found[i]);
            };
            const results = [is(first, inner, last)];

            // Of two with one name, the first in the tree is found.
            const twin = frame('twin', section, inner);
            results.push(is(first, twin, inner, last), window.twin === twin.contentWindow);
            twin.remove();
            results.push(is(first, inner, last), window.twin === last.contentWindow);

            // Frames of shadow trees and detached ones aren't in the list.
            const host = document.body.appendChild(document.createElement('div'));
            const hidden = frame('hidden', host.attachShadow({ mode: 'open' }));
            results.push(hidden.contentWindow !== null, is(first, inner, last));
            results.push(window.hidden === undefined, window.length === 3, !(3 in window));
            return results.join();
        })()"#
        ),
        Ok(["true"; 10].join(","))
    );
}

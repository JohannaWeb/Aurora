use super::blank_dom;
use crate::js_v8::V8Runtime;

#[test]
fn v8_attach_internals_requires_form_associated_and_round_trips_validity() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const out = [];
            function Plain() { HTMLElement.call(this); }
            Plain.prototype = Object.create(HTMLElement.prototype);
            Plain.prototype.constructor = Plain;
            customElements.define('x-plain-internals', Plain);
            const plain = document.createElement('x-plain-internals');
            try { plain.attachInternals(); out.push('no-throw'); }
            catch (e) { out.push('plain:' + e.name); }

            function Formy() { HTMLElement.call(this); }
            Formy.formAssociated = true;
            Formy.prototype = Object.create(HTMLElement.prototype);
            Formy.prototype.constructor = Formy;
            customElements.define('x-form-internals', Formy);
            const el = document.createElement('x-form-internals');
            const internals = el.attachInternals();
            out.push('willValidate=' + internals.willValidate);
            out.push('validBefore=' + internals.checkValidity());
            internals.setFormValue('hello');
            internals.setValidity({ valueMissing: true }, 'required');
            out.push('validAfter=' + internals.checkValidity());
            internals.setValidity({});
            out.push('validReset=' + internals.checkValidity());
            try { el.attachInternals(); out.push('no-throw'); }
            catch (e) { out.push('second:' + e.name); }
            return out.join('|');
            })()
            "#
        ),
        Ok(concat!(
            "plain:NotSupportedError|willValidate=true|validBefore=true|",
            "validAfter=false|validReset=true|second:NotSupportedError"
        )
        .to_string())
    );
}

/// The shared preamble for the form lifecycle tests: a form-associated
/// definition that records every callback it receives into `out`.
const FORM_ASSOCIATED_DEFINITION: &str = r#"
    const out = [];
    function Formy() { HTMLElement.call(this); }
    Formy.formAssociated = true;
    Formy.prototype = Object.create(HTMLElement.prototype);
    Formy.prototype.constructor = Formy;
    Formy.prototype.formAssociatedCallback = function(form) {
        out.push('assoc=' + (form ? form.getAttribute('id') : 'null'));
    };
    Formy.prototype.formDisabledCallback = function(disabled) {
        out.push('disabled=' + disabled);
    };
    Formy.prototype.formResetCallback = function() { out.push('reset'); };
"#;

#[test]
fn v8_form_associated_callback_follows_the_form_owner() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-owner-track', Formy);

            const form = document.createElement('form');
            form.setAttribute('id', 'f1');
            document.body.appendChild(form);

            const el = document.createElement('x-owner-track');
            form.appendChild(el);
            form.removeChild(el);
            return out.join('|');
            }})()
            "#
        )),
        Ok("assoc=f1|assoc=null".to_string())
    );
}

#[test]
fn v8_form_attribute_associates_across_the_document() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-form-attr', Formy);

            const target = document.createElement('form');
            target.setAttribute('id', 'target');
            document.body.appendChild(target);
            const other = document.createElement('form');
            other.setAttribute('id', 'other');
            document.body.appendChild(other);

            // Inserted inside `other`, but the form attribute points elsewhere.
            const el = document.createElement('x-form-attr');
            el.setAttribute('form', 'target');
            other.appendChild(el);

            // Repointing the attribute moves the association.
            el.setAttribute('form', 'other');
            return out.join('|');
            }})()
            "#
        )),
        Ok("assoc=target|assoc=other".to_string())
    );
}

#[test]
fn v8_form_disabled_callback_follows_an_ancestor_fieldset() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-disabled-track', Formy);

            const fieldset = document.createElement('fieldset');
            document.body.appendChild(fieldset);
            const el = document.createElement('x-disabled-track');
            fieldset.appendChild(el);

            fieldset.setAttribute('disabled', '');
            const willValidate = el.attachInternals().willValidate;
            fieldset.removeAttribute('disabled');
            return out.join('|') + '|willValidate=' + willValidate;
            }})()
            "#
        )),
        Ok("disabled=true|disabled=false|willValidate=false".to_string())
    );
}

#[test]
fn v8_form_reset_fires_reset_callback_on_owned_custom_elements() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-reset-track', Formy);

            const form = document.createElement('form');
            form.setAttribute('id', 'f1');
            document.body.appendChild(form);
            const owned = document.createElement('x-reset-track');
            form.appendChild(owned);

            // Outside the form, so it must not be reset by it.
            const unowned = document.createElement('x-reset-track');
            document.body.appendChild(unowned);

            out.length = 0;
            form.reset();
            return out.join('|');
            }})()
            "#
        )),
        Ok("reset".to_string())
    );
}

#[test]
fn v8_element_internals_form_resolves_live() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-internals-form', Formy);

            const el = document.createElement('x-internals-form');
            const internals = el.attachInternals();
            // attachInternals runs while the element is still disconnected,
            // which is exactly when a snapshot would go stale.
            const before = internals.form === null;
            const form = document.createElement('form');
            document.body.appendChild(form);
            form.appendChild(el);
            return 'before=' + before + ' after=' + (internals.form === form);
            }})()
            "#
        )),
        Ok("before=true after=true".to_string())
    );
}
